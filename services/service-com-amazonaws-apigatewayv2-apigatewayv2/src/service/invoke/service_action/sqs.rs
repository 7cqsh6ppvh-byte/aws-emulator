// SPDX-License-Identifier: CC0-1.0

//! The Amazon SQS actions a route performs first class: the message it SENDS to a queue, the
//! messages it READS off one, the message it DELETES and the queue it PURGES.
//!
//! The parameters of each are the members of that operation's own input
//! (`smithy_query(query="operation", operation="SendMessage,ReceiveMessage,DeleteMessage,
//! PurgeQueue")` on the Amazon SQS model), which is what the action takes. Every one of them
//! names the queue it acts on (`QueueUrl`), the send names the message
//! ([`SEND_MESSAGE_REQUIRED_PARAMETERS`]) and the delete names the handle it deletes by
//! ([`DELETE_MESSAGE_REQUIRED_PARAMETERS`]) — the members those inputs mark required — so an
//! integration mapping none of them names no call at all and the request is answered as an
//! integration that produced no response, never as a message nothing enqueued or a queue
//! nothing emptied, while a request that carries no value for the expression the integration
//! maps onto one of them is a bad request, which is the parent module's own rule for every
//! action's required parameters.
//!
//! The queue URL is a parameter of the in-process call and NOT a destination this process
//! connects to: the client is the emulator's own transport, addressed at the Amazon SQS
//! endpoint of the api's Region, so every one of these calls is served by the queue this
//! emulator holds.
//!
//! What the call then does is Amazon SQS's own: whether the calling role may act on that
//! queue, what the queue's own configuration does with a message, which messages a receive
//! takes and what a handle still refers to. Nothing of that is decided here; this module maps
//! the input and makes the call.
//!
//! # The form an answer is reported in
//!
//! The caller of such a route is answered the queue api's own `{Action}Response` envelope —
//! the members of `{Action}Result` beside the `ResponseMetadata` that names the request — as
//! `text/xml` ([`query_envelope`]). An action whose own output declares no member at all
//! (`DeleteMessage`, `PurgeQueue`, both `Unit`) carries no result element: there is no member
//! to state, and that interface writes none, so the envelope is the response element around
//! the `ResponseMetadata` alone.
//!
//! That is the form RECORDED for these subtypes, and relaying it is what the route exists
//! for: a client fronting a queue with an HTTP api reads the id of the message it just sent,
//! or the body, id and receipt handle of the message it just read, off this document, and the
//! behavioral recording this emulator is measured against reads those out of
//! `SendMessageResponse/SendMessageResult/MessageId` and
//! `ReceiveMessageResponse/ReceiveMessageResult/Message` and compares them with what its
//! consumer then takes off the queue — a JSON object of the same members answers it nothing.
//!
//! What decides the form is therefore NOT the protocol an SDK client of Amazon SQS speaks:
//! the model in this tree declares `awsJson1_0` (and its `awsQueryCompatible` covers that
//! service's error CODE surface, not its documents), so the in-process call this module makes
//! with the SDK is itself answered a JSON document. It is which INTERFACE of the queue api
//! API Gateway performs a first-class action over, and for these subtypes the recording shows
//! the query one. Nothing of the envelope is a shape this gateway invented for itself: the
//! element names are the action's own, the members are the ones its output shape declares, in
//! the order it declares them, and every value in it — the digests, the ids, the handles, the
//! bodies, the request named — is what Amazon SQS answered the call with.
//!
//! # The form a REFUSAL is reported in
//!
//! One interface states both halves of what it answers, so a call that interface REFUSED is
//! reported as the fault IT states: the `<ErrorResponse>` envelope carrying the refusal's
//! `Type`, `Code` and `Message` beside the `RequestId`, in the same namespace its successful
//! documents carry, under the same media type ([`query_fault`]). A client fronting a queue
//! with an HTTP api parses one wire for both — an authorization refusal and a parameter the
//! queue api will not take reach it as the document it reads either off, rather than as a body
//! it cannot parse at all — and the status, the class and the sentence stay Amazon SQS's own
//! ([`StatedFault`]): this module restates the fault that service stated, in that interface's
//! form, and words nothing of it.

use ::base64::Engine as _;
use aws_sdk_sqs::operation::RequestId as _;
use aws_sdk_sqs::types::{
    Message, MessageAttributeValue, MessageSystemAttributeName, MessageSystemAttributeNameForSends,
    MessageSystemAttributeValue, QueueAttributeName,
};
use aws_smithy_schema_server::xml_escape;
use smithy_server_runtime::OperationContext;

use super::credentials::SigningIdentity;
use super::parameters::Mapped;
use super::{Performed, StatedFault, Unperformed};

/// The `IntegrationSubtype` that names each of these actions, taken from the catalog that
/// states which subtypes are first-class (`crate::state::integration_subtype`), so the value
/// the control plane admits and the one this data plane performs are one constant.
pub const SEND_MESSAGE_SUBTYPE: &str = crate::state::integration_subtype::SQS_SEND_MESSAGE.name;
pub const RECEIVE_MESSAGE_SUBTYPE: &str =
    crate::state::integration_subtype::SQS_RECEIVE_MESSAGE.name;
pub const DELETE_MESSAGE_SUBTYPE: &str = crate::state::integration_subtype::SQS_DELETE_MESSAGE.name;
pub const PURGE_QUEUE_SUBTYPE: &str = crate::state::integration_subtype::SQS_PURGE_QUEUE.name;

/// Every parameter an integration may map onto the send: the members of
/// `SendMessageRequest`, which are what this emulator carries into the call.
///
/// The two attribute MAPS among them (`MessageAttributes`, `MessageSystemAttributes`) are
/// mapped as the JSON documents those members are ([`attributes`]), the way every other
/// structured parameter of a first-class action is.
pub const SEND_MESSAGE_PARAMETERS: &[&str] = &[
    "DelaySeconds",
    "MessageAttributes",
    "MessageBody",
    "MessageDeduplicationId",
    "MessageGroupId",
    "MessageSystemAttributes",
    "QueueUrl",
];

/// The parameters the send must carry a value for: the members `SendMessageRequest` marks
/// required, which are the arguments the control plane already holds an integration of this
/// subtype to (`crate::state::integration_subtype`).
pub const SEND_MESSAGE_REQUIRED_PARAMETERS: &[&str] =
    crate::state::integration_subtype::SQS_SEND_MESSAGE.required_parameters;

/// Every parameter an integration may map onto the receive: the members of
/// `ReceiveMessageRequest`, which are what this emulator carries into the call.
///
/// The three name LISTS among them (`AttributeNames`, `MessageSystemAttributeNames`,
/// `MessageAttributeNames`) are mapped as the JSON lists those members are ([`names`]), the
/// way every other structured parameter of a first-class action is.
pub const RECEIVE_MESSAGE_PARAMETERS: &[&str] = &[
    "AttributeNames",
    "MaxNumberOfMessages",
    "MessageAttributeNames",
    "MessageSystemAttributeNames",
    "QueueUrl",
    "ReceiveRequestAttemptId",
    "VisibilityTimeout",
    "WaitTimeSeconds",
];

/// The parameters the receive must carry a value for: the one member
/// `ReceiveMessageRequest` marks required, which is the argument the control plane already
/// holds an integration of this subtype to.
pub const RECEIVE_MESSAGE_REQUIRED_PARAMETERS: &[&str] =
    crate::state::integration_subtype::SQS_RECEIVE_MESSAGE.required_parameters;

/// Every parameter an integration may map onto the delete: the members of
/// `DeleteMessageRequest`, both of which that input marks required.
pub const DELETE_MESSAGE_PARAMETERS: &[&str] = &["QueueUrl", "ReceiptHandle"];

/// The parameters the delete must carry a value for, from the same catalog.
pub const DELETE_MESSAGE_REQUIRED_PARAMETERS: &[&str] =
    crate::state::integration_subtype::SQS_DELETE_MESSAGE.required_parameters;

/// Every parameter an integration may map onto the purge: the one member
/// `PurgeQueueRequest` declares, which it marks required.
pub const PURGE_QUEUE_PARAMETERS: &[&str] = &["QueueUrl"];

/// The parameters the purge must carry a value for, from the same catalog.
pub const PURGE_QUEUE_REQUIRED_PARAMETERS: &[&str] =
    crate::state::integration_subtype::SQS_PURGE_QUEUE.required_parameters;

/// The `arnNamespace` Amazon SQS publishes its endpoint and signs under, which is the
/// endpoint label the in-process client is addressed at.
const SQS_ENDPOINT: &str = "sqs";

/// The action of the Amazon SQS api each subtype performs, which is what the envelope its
/// answer is reported in is named after (`{Action}Response` / `{Action}Result`).
const SEND_MESSAGE_ACTION: &str = "SendMessage";
const RECEIVE_MESSAGE_ACTION: &str = "ReceiveMessage";
const DELETE_MESSAGE_ACTION: &str = "DeleteMessage";
const PURGE_QUEUE_ACTION: &str = "PurgeQueue";

/// The members of the mapping these actions read, spelled as an integration's
/// `RequestParameters` spell them.
const QUEUE_URL: &str = "QueueUrl";
const MESSAGE_BODY: &str = "MessageBody";
const RECEIPT_HANDLE: &str = "ReceiptHandle";
const DELAY_SECONDS: &str = "DelaySeconds";
const MESSAGE_DEDUPLICATION_ID: &str = "MessageDeduplicationId";
const MESSAGE_GROUP_ID: &str = "MessageGroupId";
const MAX_NUMBER_OF_MESSAGES: &str = "MaxNumberOfMessages";
const VISIBILITY_TIMEOUT: &str = "VisibilityTimeout";
const WAIT_TIME_SECONDS: &str = "WaitTimeSeconds";
const RECEIVE_REQUEST_ATTEMPT_ID: &str = "ReceiveRequestAttemptId";
const MESSAGE_ATTRIBUTES: &str = "MessageAttributes";
const MESSAGE_SYSTEM_ATTRIBUTES: &str = "MessageSystemAttributes";
const ATTRIBUTE_NAMES: &str = "AttributeNames";
const MESSAGE_SYSTEM_ATTRIBUTE_NAMES: &str = "MessageSystemAttributeNames";
const MESSAGE_ATTRIBUTE_NAMES: &str = "MessageAttributeNames";

/// The members of one attribute value, spelled as the structure that carries it declares them
/// (`smithy_query(query="shape", shape="MessageAttributeValue")`): the type it declares, which
/// that structure marks required, the two values it may carry and the two lists it reserves.
const DATA_TYPE: &str = "DataType";
const STRING_VALUE: &str = "StringValue";
const BINARY_VALUE: &str = "BinaryValue";
const STRING_LIST_VALUES: &str = "StringListValues";
const BINARY_LIST_VALUES: &str = "BinaryListValues";

/// The namespace the query interface of the queue api states its documents in: the
/// `doc/{api version}` namespace it publishes, for the api version the model declares
/// (`smithy_query(query="service_info")` reports `"version": "2012-11-05"`).
const SQS_QUERY_NAMESPACE: &str = "http://queue.amazonaws.com/doc/2012-11-05/";

/// The queue the mapping names, or the reason there is no call to make.
///
/// Every one of these actions acts on one queue, and an integration mapping nothing at all
/// for that member names none: that is the "integration produced no response" class rather
/// than a call against some other queue.
fn queue_url<'m>(mapped: &'m Mapped, subtype: &str) -> Result<&'m str, Unperformed> {
    mapped.get(QUEUE_URL).ok_or_else(|| {
        Unperformed::NotPerformed(format!(
            "the integration maps no {QUEUE_URL}, which {subtype} requires"
        ))
    })
}

/// One mapped value as the INTEGER member `parameter` is: a value that is not one is not an
/// argument the action can be called with, so the request is reported rather than called
/// without it.
fn integer(value: &str, parameter: &str) -> Result<i32, Unperformed> {
    value.parse::<i32>().map_err(|error| {
        Unperformed::NotPerformed(format!(
            "the integration maps a {parameter} this action cannot be called with: {error}"
        ))
    })
}

/// One attribute of a message as a mapped document states it: the type the structure that
/// carries it marks required, and whichever of its values that document carries.
///
/// The members are the same for both attribute maps of the send — `MessageAttributeValue` and
/// `MessageSystemAttributeValue` declare the same five — so one reading serves both, and each
/// call builds the type its own member targets from it.
#[derive(Debug, Clone)]
struct Attribute {
    data_type: String,
    string_value: Option<String>,
    binary_value: Option<Vec<u8>>,
    string_list_values: Vec<String>,
    binary_list_values: Vec<Vec<u8>>,
}

/// The entries a mapped MAP parameter states: the JSON object that member is, one entry per
/// pair.
///
/// A mapping resolves one value per parameter, and a value selected out of the request that is
/// not itself text is carried as the JSON it is (`super::parameters`), so a member whose
/// modelled type is a MAP takes that document — read here as the map it is, exactly as the
/// sibling actions read a mapped LIST ([`names`]).
///
/// A value that is no object of attribute values is not a map the action can be called with,
/// so the request is reported rather than sent without what the integration asked to send.
fn attributes(value: &str, parameter: &str) -> Result<Vec<(String, Attribute)>, Unperformed> {
    let unreadable = |detail: String| {
        Unperformed::NotPerformed(format!(
            "the integration maps a {parameter} this action cannot be called with: {detail}"
        ))
    };
    let document = ::serde_json::from_str::<::serde_json::Value>(value)
        .map_err(|error| unreadable(error.to_string()))?;
    let ::serde_json::Value::Object(entries) = document else {
        return Err(unreadable("it states no map of attributes".to_string()));
    };
    entries
        .into_iter()
        .map(|(name, stated)| {
            let attribute = attribute(&stated)
                .ok_or_else(|| unreadable(format!("its {name} entry is not an attribute value")))?;
            Ok((name, attribute))
        })
        .collect()
}

/// One entry of such a map, or `None` for a value that is no attribute at all: one stating no
/// `DataType`, which the structure marks required, or one whose blob is not the base64 this
/// wire states a blob in.
fn attribute(stated: &::serde_json::Value) -> Option<Attribute> {
    let data_type = stated.get(DATA_TYPE)?.as_str()?.to_string();
    let binary_value = match stated.get(BINARY_VALUE) {
        None | Some(::serde_json::Value::Null) => None,
        Some(value) => Some(blob(value)?),
    };
    let mut binary_list_values = Vec::new();
    for listed in listed(stated.get(BINARY_LIST_VALUES)) {
        binary_list_values.push(blob(listed)?);
    }
    Some(Attribute {
        data_type,
        string_value: stated
            .get(STRING_VALUE)
            .and_then(::serde_json::Value::as_str)
            .map(str::to_string),
        binary_value,
        string_list_values: listed(stated.get(STRING_LIST_VALUES))
            .iter()
            .filter_map(|listed| listed.as_str().map(str::to_string))
            .collect(),
        binary_list_values,
    })
}

/// The bytes a stated blob carries: the base64 this wire states one in, which is the same
/// encoding the receive's answer writes a blob back out as ([`attribute_value`]).
fn blob(stated: &::serde_json::Value) -> Option<Vec<u8>> {
    ::base64::engine::general_purpose::STANDARD
        .decode(stated.as_str()?)
        .ok()
}

/// One built attribute value, or the reason the action cannot be called with it: the only
/// member either structure marks required is the `DataType`, which every entry states, so a
/// build that still fails is a value the action cannot take.
fn built<Value, Error: ::std::fmt::Display>(
    built: Result<Value, Error>,
    parameter: &str,
) -> Result<Value, Unperformed> {
    built.map_err(|error| {
        Unperformed::NotPerformed(format!(
            "the integration maps a {parameter} this action cannot be called with: {error}"
        ))
    })
}

/// The elements of a stated list, and none for a value that is no list.
fn listed(stated: Option<&::serde_json::Value>) -> &[::serde_json::Value] {
    stated
        .and_then(::serde_json::Value::as_array)
        .map_or(&[], Vec::as_slice)
}

/// The names a mapped LIST parameter states: the JSON list that member is. A value that is no
/// list names ONE name, which is the single-entry case of the same member — the reading a
/// mapped list gets wherever a first-class action takes one (`super::eventbridge`).
fn names(mapped: Option<&str>) -> Vec<String> {
    let Some(value) = mapped else {
        return Vec::new();
    };
    match ::serde_json::from_str::<::serde_json::Value>(value) {
        Ok(::serde_json::Value::Array(entries)) => entries
            .iter()
            .map(|entry| match entry {
                ::serde_json::Value::String(text) => text.clone(),
                other => other.to_string(),
            })
            .collect(),
        _ => vec![value.to_string()],
    }
}

/// Why one of these calls produced no answer of its own: the parent module's own reading of
/// that ([`super::unperformed`]), with a refusal the queue api STATED restated as the fault
/// its query interface states ([`query_fault`]) — the interface every one of these actions is
/// performed over, so the caller parses one wire whether the call was served or refused.
fn refused<Error>(
    action: &str,
    error: &::aws_smithy_runtime_api::client::result::SdkError<
        Error,
        ::aws_smithy_runtime_api::http::Response,
    >,
) -> Unperformed
where
    Error: ::aws_smithy_types::error::metadata::ProvideErrorMetadata,
{
    super::unperformed_in_query_form(action, error, query_fault)
}

/// The document the QUERY INTERFACE of the queue api states a FAULT in: the `Type` naming
/// which side the fault is on, the `Code` naming the class and the `Message` stating it, inside
/// the `Error` that interface wraps them in, beside the `RequestId` of the call — all of it
/// under the root element and in the namespace that interface states a fault under, which is
/// the same namespace its successful documents carry ([`query_envelope`]).
///
/// Written the way the framework's own `awsQuery` error renderer writes one
/// (`aws_smithy_schema_server::query_error_body`), with every value escaped through the one XML
/// escaper the framework exposes, so the envelope is well formed whatever the service stated.
/// Nothing in it is this gateway's: the three values are the ones Amazon SQS named for the
/// refusal, and the request is the one it named for the call it served — a refusal that named
/// none is named by a freshly minted id, exactly as an answer that named none is.
fn query_fault(fault: StatedFault<'_>) -> String {
    let request = fault
        .request
        .map(str::to_string)
        .unwrap_or_else(::service_common::query_error_envelope::new_request_id);
    format!(
        "<?xml version=\"1.0\"?><ErrorResponse xmlns=\"{}\"><Error><Type>{}</Type>\
         <Code>{}</Code><Message>{}</Message></Error><RequestId>{}</RequestId></ErrorResponse>",
        xml_escape(SQS_QUERY_NAMESPACE),
        xml_escape(fault.fault),
        xml_escape(fault.code),
        xml_escape(fault.message),
        xml_escape(&request)
    )
}

/// Send the mapped message, and answer the document Amazon SQS returned.
pub async fn send_message(
    ctx: &OperationContext<'_>,
    region: &str,
    identity: Option<&SigningIdentity>,
    mapped: &Mapped,
) -> Result<Performed, Unperformed> {
    let (Some(queue_url), Some(body)) = (mapped.get(QUEUE_URL), mapped.get(MESSAGE_BODY)) else {
        return Err(Unperformed::NotPerformed(format!(
            "the integration maps no {QUEUE_URL} and {MESSAGE_BODY}, which \
             {SEND_MESSAGE_SUBTYPE} requires"
        )));
    };
    let client = action_client!(aws_sdk_sqs, ctx.callback(), SQS_ENDPOINT, region, identity);
    let mut call = client.send_message().queue_url(queue_url).message_body(body);
    if let Some(delay) = mapped.get(DELAY_SECONDS) {
        // `DelaySeconds` is an integer member, so a mapped value that is not one is not a
        // delay the action can be called with.
        call = call.delay_seconds(integer(delay, DELAY_SECONDS)?);
    }
    if let Some(deduplication_id) = mapped.get(MESSAGE_DEDUPLICATION_ID) {
        call = call.message_deduplication_id(deduplication_id);
    }
    if let Some(group_id) = mapped.get(MESSAGE_GROUP_ID) {
        call = call.message_group_id(group_id);
    }
    // The two attribute MAPS of the input, each read as the map the member is and sent with
    // the message: the attributes travel with it, so a consumer reads what the mapping put on
    // it, and the digest the action answers for them is the service's own.
    if let Some(stated) = mapped.get(MESSAGE_ATTRIBUTES) {
        for (name, attribute) in attributes(stated, MESSAGE_ATTRIBUTES)? {
            let mut value = MessageAttributeValue::builder().data_type(&attribute.data_type);
            if let Some(text) = &attribute.string_value {
                value = value.string_value(text);
            }
            if let Some(bytes) = &attribute.binary_value {
                value = value.binary_value(::aws_smithy_types::Blob::new(bytes.clone()));
            }
            for listed in &attribute.string_list_values {
                value = value.string_list_values(listed);
            }
            for listed in &attribute.binary_list_values {
                value = value.binary_list_values(::aws_smithy_types::Blob::new(listed.clone()));
            }
            call = call.message_attributes(name, built(value.build(), MESSAGE_ATTRIBUTES)?);
        }
    }
    if let Some(stated) = mapped.get(MESSAGE_SYSTEM_ATTRIBUTES) {
        for (name, attribute) in attributes(stated, MESSAGE_SYSTEM_ATTRIBUTES)? {
            // The KEY of this map is an enum member, and a name outside that enum is carried
            // as the name it is: whether the queue api takes it is that service's decision,
            // the way every other value of the call is.
            let name = MessageSystemAttributeNameForSends::from(name.as_str());
            let mut value =
                MessageSystemAttributeValue::builder().data_type(&attribute.data_type);
            if let Some(text) = &attribute.string_value {
                value = value.string_value(text);
            }
            if let Some(bytes) = &attribute.binary_value {
                value = value.binary_value(::aws_smithy_types::Blob::new(bytes.clone()));
            }
            for listed in &attribute.string_list_values {
                value = value.string_list_values(listed);
            }
            for listed in &attribute.binary_list_values {
                value = value.binary_list_values(::aws_smithy_types::Blob::new(listed.clone()));
            }
            call = call.message_system_attributes(
                name,
                built(value.build(), MESSAGE_SYSTEM_ATTRIBUTES)?,
            );
        }
    }
    let sent = call
        .send()
        .await
        .map_err(|error| refused(SEND_MESSAGE_SUBTYPE, &error))?;
    // The members of the action's result, in the order its output shape declares them.
    let answered: [(&str, Option<&str>); 5] = [
        ("MD5OfMessageBody", sent.md5_of_message_body()),
        ("MD5OfMessageAttributes", sent.md5_of_message_attributes()),
        (
            "MD5OfMessageSystemAttributes",
            sent.md5_of_message_system_attributes(),
        ),
        ("MessageId", sent.message_id()),
        ("SequenceNumber", sent.sequence_number()),
    ];
    Ok(Performed::query_envelope(query_envelope(
        SEND_MESSAGE_ACTION,
        Some(&members(&answered)),
        sent.request_id(),
    )))
}

/// Read the mapped queue, and answer the document Amazon SQS returned.
pub async fn receive_message(
    ctx: &OperationContext<'_>,
    region: &str,
    identity: Option<&SigningIdentity>,
    mapped: &Mapped,
) -> Result<Performed, Unperformed> {
    let queue_url = queue_url(mapped, RECEIVE_MESSAGE_SUBTYPE)?;
    let client = action_client!(aws_sdk_sqs, ctx.callback(), SQS_ENDPOINT, region, identity);
    let mut call = client.receive_message().queue_url(queue_url);
    // The three integer members of the input, each read as the integer it is.
    if let Some(maximum) = mapped.get(MAX_NUMBER_OF_MESSAGES) {
        call = call.max_number_of_messages(integer(maximum, MAX_NUMBER_OF_MESSAGES)?);
    }
    if let Some(visibility) = mapped.get(VISIBILITY_TIMEOUT) {
        call = call.visibility_timeout(integer(visibility, VISIBILITY_TIMEOUT)?);
    }
    if let Some(wait) = mapped.get(WAIT_TIME_SECONDS) {
        call = call.wait_time_seconds(integer(wait, WAIT_TIME_SECONDS)?);
    }
    if let Some(attempt) = mapped.get(RECEIVE_REQUEST_ATTEMPT_ID) {
        call = call.receive_request_attempt_id(attempt);
    }
    // The three name LISTS of the input, each read as the list the member is: which attributes
    // the answer is asked to carry back for every message it takes.
    for name in names(mapped.get(ATTRIBUTE_NAMES)) {
        // The member the model DEPRECATES in favour of the one below it ("AttributeNames has
        // been replaced by MessageSystemAttributeNames") and still DECLARES, so an integration
        // mapping it names a parameter the action still takes, and is called with it.
        #[allow(deprecated)]
        {
            call = call.attribute_names(QueueAttributeName::from(name.as_str()));
        }
    }
    for name in names(mapped.get(MESSAGE_SYSTEM_ATTRIBUTE_NAMES)) {
        call = call.message_system_attribute_names(MessageSystemAttributeName::from(name.as_str()));
    }
    for name in names(mapped.get(MESSAGE_ATTRIBUTE_NAMES)) {
        call = call.message_attribute_names(name);
    }
    let received = call
        .send()
        .await
        .map_err(|error| refused(RECEIVE_MESSAGE_SUBTYPE, &error))?;
    // The one member `ReceiveMessageResult` declares is the LIST of messages the receive
    // took, which this interface writes flattened: one `Message` element per message, under
    // the name the member's own `@xmlName` states.
    let result: String = received.messages().iter().map(message_element).collect();
    Ok(Performed::query_envelope(query_envelope(
        RECEIVE_MESSAGE_ACTION,
        Some(&result),
        received.request_id(),
    )))
}

/// Delete the mapped message, and answer the document Amazon SQS returned.
pub async fn delete_message(
    ctx: &OperationContext<'_>,
    region: &str,
    identity: Option<&SigningIdentity>,
    mapped: &Mapped,
) -> Result<Performed, Unperformed> {
    let queue_url = queue_url(mapped, DELETE_MESSAGE_SUBTYPE)?;
    let Some(receipt_handle) = mapped.get(RECEIPT_HANDLE) else {
        return Err(Unperformed::NotPerformed(format!(
            "the integration maps no {RECEIPT_HANDLE}, which {DELETE_MESSAGE_SUBTYPE} requires"
        )));
    };
    let client = action_client!(aws_sdk_sqs, ctx.callback(), SQS_ENDPOINT, region, identity);
    let deleted = client
        .delete_message()
        .queue_url(queue_url)
        .receipt_handle(receipt_handle)
        .send()
        .await
        .map_err(|error| refused(DELETE_MESSAGE_SUBTYPE, &error))?;
    // `DeleteMessage` answers no member at all, so the envelope carries no result element
    // (see the module docs).
    Ok(Performed::query_envelope(query_envelope(
        DELETE_MESSAGE_ACTION,
        None,
        deleted.request_id(),
    )))
}

/// Purge the mapped queue, and answer the document Amazon SQS returned.
pub async fn purge_queue(
    ctx: &OperationContext<'_>,
    region: &str,
    identity: Option<&SigningIdentity>,
    mapped: &Mapped,
) -> Result<Performed, Unperformed> {
    let queue_url = queue_url(mapped, PURGE_QUEUE_SUBTYPE)?;
    let client = action_client!(aws_sdk_sqs, ctx.callback(), SQS_ENDPOINT, region, identity);
    let purged = client
        .purge_queue()
        .queue_url(queue_url)
        .send()
        .await
        .map_err(|error| refused(PURGE_QUEUE_SUBTYPE, &error))?;
    // `PurgeQueue` answers no member either.
    Ok(Performed::query_envelope(query_envelope(
        PURGE_QUEUE_ACTION,
        None,
        purged.request_id(),
    )))
}

/// The document the QUERY INTERFACE of the queue api answers `action` with: the result the
/// service answered under `{action}Result`, and the `ResponseMetadata` that names the
/// request, both inside the `{action}Response` element that interface wraps them in (see the
/// module docs for why this is the form a first-class action is relayed in).
///
/// `result` is the content of that result element, already written as this interface writes
/// the action's own members; `None` is an action whose output declares NO member, for which
/// that interface writes no result element at all.
///
/// Written the way this emulator's own query serializer writes an answer
/// (`vendor/smithy-schema-server/src/query.rs`), with every value escaped through the one
/// XML escaper the framework exposes, so the envelope is well formed whatever the service
/// answered. A member the service answered nothing for is LEFT OFF, which is how an absent
/// member is written on this wire.
///
/// The request named is the one the SERVICE named for the call it served, since this envelope
/// is that call's answer; a call whose answer named none is named by a freshly minted id, the
/// way every other `ResponseMetadata/RequestId` this tree reports is.
fn query_envelope(action: &str, result: Option<&str>, request: Option<&str>) -> String {
    let mut envelope = format!(
        "<{action}Response xmlns=\"{}\">",
        xml_escape(SQS_QUERY_NAMESPACE)
    );
    if let Some(result) = result {
        envelope.push_str(&format!("<{action}Result>{result}</{action}Result>"));
    }
    let request_id = request
        .map(str::to_string)
        .unwrap_or_else(::service_common::query_error_envelope::new_request_id);
    envelope.push_str(&format!(
        "<ResponseMetadata><RequestId>{}</RequestId></ResponseMetadata></{action}Response>",
        xml_escape(&request_id)
    ));
    envelope
}

/// The members of one result or one structure, each written as `<member>value</member>` and
/// each one the service answered nothing for left off.
fn members(answered: &[(&str, Option<&str>)]) -> String {
    let mut written = String::new();
    for (member, value) in answered {
        if let Some(value) = value {
            written.push_str(&element(member, value));
        }
    }
    written
}

/// One element carrying one value, escaped.
fn element(name: &str, value: &str) -> String {
    format!("<{name}>{}</{name}>", xml_escape(value))
}

/// One `<Message>` element of a receive's result: the members `Message` declares, in the
/// order it declares them, each left off when the queue answered nothing for it.
///
/// The two MAPS among them are written as this interface writes a map: one entry element per
/// pair, carrying the `Name` and `Value` elements the map's own key and value `@xmlName`
/// state, under the entry name the member's own `@xmlName` states (`Attribute` for the
/// system attributes, `MessageAttribute` for the message's own). The entries of each are
/// written in NAME order, because the map Amazon SQS answered is unordered and an answer has
/// to be one document.
fn message_element(message: &Message) -> String {
    let mut written = members(&[
        ("MessageId", message.message_id()),
        ("ReceiptHandle", message.receipt_handle()),
        ("MD5OfBody", message.md5_of_body()),
        ("Body", message.body()),
    ]);
    if let Some(attributes) = message.attributes() {
        let mut entries: Vec<(&str, &str)> = attributes
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        entries.sort_unstable();
        for (name, value) in entries {
            written.push_str(&format!(
                "<Attribute>{}{}</Attribute>",
                element("Name", name),
                element("Value", value)
            ));
        }
    }
    written.push_str(&members(&[(
        "MD5OfMessageAttributes",
        message.md5_of_message_attributes(),
    )]));
    if let Some(attributes) = message.message_attributes() {
        let mut names: Vec<&String> = attributes.keys().collect();
        names.sort_unstable();
        for name in names {
            let Some(value) = attributes.get(name) else {
                continue;
            };
            written.push_str(&format!(
                "<MessageAttribute>{}<Value>{}</Value></MessageAttribute>",
                element("Name", name),
                attribute_value(value)
            ));
        }
    }
    format!("<Message>{written}</Message>")
}

/// The members of one `MessageAttributeValue`, in the order that structure declares them: the
/// two values an attribute carries, the two lists it reserves, and the `DataType` it marks
/// required. A blob is written as the base64 this wire states one in.
fn attribute_value(value: &MessageAttributeValue) -> String {
    let mut written = members(&[("StringValue", value.string_value())]);
    if let Some(binary) = value.binary_value() {
        written.push_str(&element(
            "BinaryValue",
            &::base64::engine::general_purpose::STANDARD.encode(binary.as_ref()),
        ));
    }
    for listed in value.string_list_values() {
        written.push_str(&element("StringListValue", listed));
    }
    for listed in value.binary_list_values() {
        written.push_str(&element(
            "BinaryListValue",
            &::base64::engine::general_purpose::STANDARD.encode(listed.as_ref()),
        ));
    }
    written.push_str(&element("DataType", value.data_type()));
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the envelope carries the members the service answered, under the result element
    /// the action names, and leaves off every member it answered nothing for.
    #[test]
    fn the_envelope_carries_the_members_the_service_answered() {
        /// One case: what the service answered, the request it named for the call it served,
        /// the fragments the envelope must then carry, and the ones it must not.
        struct Row {
            case: &'static str,
            answered: &'static [(&'static str, Option<&'static str>)],
            request: Option<&'static str>,
            expected: &'static [&'static str],
            absent: &'static [&'static str],
        }
        // Rows differ along WHAT the service answered: every member, the two a standard
        // queue's send answers, nothing at all, and a value carrying XML metacharacters.
        let rows: &[Row] = &[
            Row {
                case: "every member of the result",
                answered: &[
                    ("MD5OfMessageBody", Some("7299ee64a9c302c7c74ebf3dc3dcc03f")),
                    ("MessageId", Some("m-1")),
                    ("SequenceNumber", Some("18849496460467696128")),
                ],
                request: Some("27daac76-34dd-47df-bd01-1f6e873584a0"),
                expected: &[
                    "<MD5OfMessageBody>7299ee64a9c302c7c74ebf3dc3dcc03f</MD5OfMessageBody>",
                    "<MessageId>m-1</MessageId>",
                    "<SequenceNumber>18849496460467696128</SequenceNumber>",
                    "<RequestId>27daac76-34dd-47df-bd01-1f6e873584a0</RequestId>",
                ],
                absent: &[],
            },
            Row {
                case: "the members a standard queue's send answers",
                answered: &[
                    ("MD5OfMessageBody", Some("d41d8cd98f00b204e9800998ecf8427e")),
                    ("MessageId", Some("m-2")),
                    ("SequenceNumber", None),
                ],
                request: Some("9f0a1b2c-3d4e-5f60-7182-93a4b5c6d7e8"),
                expected: &["<MessageId>m-2</MessageId>"],
                absent: &["SequenceNumber"],
            },
            Row {
                case: "nothing at all, and no request named",
                answered: &[("MessageId", None)],
                request: None,
                expected: &["<SendMessageResult></SendMessageResult>"],
                absent: &["MessageId"],
            },
            Row {
                case: "a value carrying XML metacharacters",
                answered: &[("MessageId", Some("a<b&c"))],
                request: None,
                expected: &["<MessageId>a&lt;b&amp;c</MessageId>"],
                absent: &["a<b&c"],
            },
        ];
        for row in rows {
            let case = row.case;
            let envelope = query_envelope(
                SEND_MESSAGE_ACTION,
                Some(&members(row.answered)),
                row.request,
            );
            assert!(
                envelope.starts_with(&format!(
                    "<SendMessageResponse xmlns=\"{SQS_QUERY_NAMESPACE}\"><SendMessageResult>"
                )),
                "case {case:?}: expected the action's own envelope, got {envelope:?}"
            );
            assert!(
                envelope.ends_with("</SendMessageResponse>"),
                "case {case:?}: expected a closed envelope, got {envelope:?}"
            );
            for fragment in row.expected {
                assert!(
                    envelope.contains(fragment),
                    "case {case:?}: expected {fragment:?} in {envelope:?}"
                );
            }
            for fragment in row.absent {
                assert!(
                    !envelope.contains(fragment),
                    "case {case:?}: expected no {fragment:?} in {envelope:?}"
                );
            }
        }
    }

    /// RULE: an action whose own output declares no member carries no result element at all —
    /// the response element holds the `ResponseMetadata` alone — while one that declares
    /// members always carries that element, empty when the service answered nothing.
    #[test]
    fn an_action_answering_no_member_carries_no_result_element() {
        // Rows differ along the action and what it answered: the two Amazon SQS actions whose
        // output is `Unit`, and one that answers members but answered none of them here.
        let rows: &[(&str, &str, Option<&str>)] = &[
            ("the delete", DELETE_MESSAGE_ACTION, None),
            ("the purge", PURGE_QUEUE_ACTION, None),
            (
                "a receive that took no message",
                RECEIVE_MESSAGE_ACTION,
                Some(""),
            ),
        ];
        for (case, action, result) in rows {
            let envelope = query_envelope(action, *result, Some("27daac76-34dd-47df-bd01-1f"));
            let expected = match result {
                Some(_) => format!(
                    "<{action}Response xmlns=\"{SQS_QUERY_NAMESPACE}\"><{action}Result>\
                     </{action}Result><ResponseMetadata><RequestId>\
                     27daac76-34dd-47df-bd01-1f</RequestId></ResponseMetadata>\
                     </{action}Response>"
                ),
                None => format!(
                    "<{action}Response xmlns=\"{SQS_QUERY_NAMESPACE}\"><ResponseMetadata>\
                     <RequestId>27daac76-34dd-47df-bd01-1f</RequestId></ResponseMetadata>\
                     </{action}Response>"
                ),
            };
            assert_eq!(
                envelope, expected,
                "case {case:?}: expected {expected:?}, got {envelope:?}"
            );
        }
    }

    /// RULE: a message is written as the members `Message` declares, in that order, each one
    /// the queue answered nothing for left off, and each map's entries in name order.
    #[test]
    fn a_message_is_written_as_the_members_it_declares() {
        use ::aws_smithy_types::Blob;
        use aws_sdk_sqs::types::MessageSystemAttributeName;

        /// One case: the message the queue answered, and the document it is written as.
        struct Row {
            case: &'static str,
            message: Message,
            expected: String,
        }
        let rows: Vec<Row> = vec![
            Row {
                case: "the members every receive answers",
                message: Message::builder()
                    .message_id("m-1")
                    .receipt_handle("h-1")
                    .md5_of_body("d41d8cd98f00b204e9800998ecf8427e")
                    .body("a marker")
                    .build(),
                expected: "<Message><MessageId>m-1</MessageId><ReceiptHandle>h-1\
                           </ReceiptHandle><MD5OfBody>d41d8cd98f00b204e9800998ecf8427e\
                           </MD5OfBody><Body>a marker</Body></Message>"
                    .to_string(),
            },
            Row {
                case: "a message the queue answered nothing but its body for",
                message: Message::builder().body("a marker").build(),
                expected: "<Message><Body>a marker</Body></Message>".to_string(),
            },
            Row {
                case: "a body carrying XML metacharacters",
                message: Message::builder().body("a<b&c").build(),
                expected: "<Message><Body>a&lt;b&amp;c</Body></Message>".to_string(),
            },
            Row {
                case: "the system attributes a receive asked for, out of name order",
                message: Message::builder()
                    .message_id("m-2")
                    .attributes(MessageSystemAttributeName::SentTimestamp, "1793241840725")
                    .attributes(MessageSystemAttributeName::ApproximateReceiveCount, "1")
                    .build(),
                expected: "<Message><MessageId>m-2</MessageId><Attribute><Name>\
                           ApproximateReceiveCount</Name><Value>1</Value></Attribute>\
                           <Attribute><Name>SentTimestamp</Name><Value>1793241840725</Value>\
                           </Attribute></Message>"
                    .to_string(),
            },
            Row {
                case: "a message attribute of each kind of value",
                message: Message::builder()
                    .message_id("m-3")
                    .md5_of_message_attributes("3ae8f24a165a8cedc005670c81a27295")
                    .message_attributes(
                        "note",
                        MessageAttributeValue::builder()
                            .string_value("placed")
                            .data_type("String")
                            .build()
                            .expect("a DataType is all this value requires"),
                    )
                    .message_attributes(
                        "blob",
                        MessageAttributeValue::builder()
                            .binary_value(Blob::new(&b"\x00\x01"[..]))
                            .data_type("Binary")
                            .build()
                            .expect("a DataType is all this value requires"),
                    )
                    .build(),
                expected: "<Message><MessageId>m-3</MessageId><MD5OfMessageAttributes>\
                           3ae8f24a165a8cedc005670c81a27295</MD5OfMessageAttributes>\
                           <MessageAttribute><Name>blob</Name><Value><BinaryValue>AAE=\
                           </BinaryValue><DataType>Binary</DataType></Value>\
                           </MessageAttribute><MessageAttribute><Name>note</Name><Value>\
                           <StringValue>placed</StringValue><DataType>String</DataType>\
                           </Value></MessageAttribute></Message>"
                    .to_string(),
            },
        ];
        for row in &rows {
            let case = row.case;
            let written = message_element(&row.message);
            assert_eq!(
                written, row.expected,
                "case {case:?}: expected {:?}, got {written:?}",
                row.expected
            );
        }
    }

    /// RULE: the `ResponseMetadata` names the request the SERVICE named for the call it
    /// served, and a call whose answer named none is named by a fresh id of its own.
    #[test]
    fn the_envelope_names_the_request_the_service_named() {
        let case = "the request the service named";
        let named = query_envelope(
            SEND_MESSAGE_ACTION,
            Some(&members(&[("MessageId", Some("m-1"))])),
            Some("27daac76-34dd-47df-bd01-1f6e873584a0"),
        );
        assert_eq!(
            request_id_of(&named).as_deref(),
            Some("27daac76-34dd-47df-bd01-1f6e873584a0"),
            "case {case:?}: expected the service's own request id, got {named:?}"
        );
        let case = "three answers naming no request";
        let envelopes: Vec<String> = (0..3)
            .map(|_| {
                query_envelope(
                    SEND_MESSAGE_ACTION,
                    Some(&members(&[("MessageId", Some("m-1"))])),
                    None,
                )
            })
            .collect();
        let mut ids = Vec::new();
        for envelope in &envelopes {
            let id = request_id_of(envelope)
                .unwrap_or_else(|| panic!("case {case:?}: no request id in {envelope:?}"));
            assert!(
                ::service_common::query_error_envelope::is_request_id(&id),
                "case {case:?}: expected the form every AWS request id carries, got {id:?}"
            );
            ids.push(id);
        }
        ids.sort();
        ids.dedup();
        assert_eq!(
            ids.len(),
            envelopes.len(),
            "case {case:?}: expected each answer to name its own request, got {ids:?}"
        );
    }

    /// RULE: a mapping that names no queue names no call at all, and is reported as an
    /// integration that produced no response rather than performed against another queue.
    #[test]
    fn a_mapping_naming_no_queue_names_no_call() {
        let unmapped = Mapped::default();
        for subtype in [
            RECEIVE_MESSAGE_SUBTYPE,
            DELETE_MESSAGE_SUBTYPE,
            PURGE_QUEUE_SUBTYPE,
        ] {
            let reported = queue_url(&unmapped, subtype);
            assert!(
                matches!(reported, Err(Unperformed::NotPerformed(_))),
                "case {subtype:?}: expected no call to be named, got {reported:?}"
            );
        }
    }

    /// RULE: an integer member is read as the integer it is, and a mapped value that is not
    /// one is no argument the action can be called with.
    #[test]
    fn an_integer_parameter_is_read_as_the_integer_it_is() {
        // Rows differ along the VALUE mapped: the bounds a count carries, zero, a negative
        // one, text, a decimal and an empty value.
        let rows: &[(&str, Option<i32>)] = &[
            ("1", Some(1)),
            ("10", Some(10)),
            ("0", Some(0)),
            ("-1", Some(-1)),
            ("43200", Some(43_200)),
            ("ten", None),
            ("1.5", None),
            ("", None),
        ];
        for (value, expected) in rows {
            let read = integer(value, MAX_NUMBER_OF_MESSAGES);
            match expected {
                Some(expected) => assert_eq!(
                    read.as_ref().ok(),
                    Some(expected),
                    "case {value:?}: expected {expected}, got {read:?}"
                ),
                None => assert!(
                    matches!(read, Err(Unperformed::NotPerformed(_))),
                    "case {value:?}: expected no argument at all, got {read:?}"
                ),
            }
        }
    }

    /// RULE: a mapped MAP parameter is read as the JSON object that member is — one entry per
    /// pair, each carrying the type the structure requires and whichever of its values the
    /// document states — and a value that is no such object is no argument the action can be
    /// called with.
    #[test]
    fn a_mapped_attribute_map_is_read_as_the_object_the_member_is() {
        /// One case: the mapped value, and the entries it states as
        /// `(name, DataType, StringValue, the bytes of BinaryValue)`.
        type Entry = (&'static str, &'static str, Option<&'static str>, Option<&'static [u8]>);
        // Rows differ along the DOCUMENT mapped: one attribute, two, a binary value, an empty
        // map, a value that is no object, a value that is no JSON at all, an entry stating no
        // `DataType`, and one whose blob is not base64.
        let rows: &[(&str, &str, Option<&[Entry]>)] = &[
            (
                "one string attribute",
                r#"{"kind":{"DataType":"String","StringValue":"order"}}"#,
                Some(&[("kind", "String", Some("order"), None)]),
            ),
            (
                "two attributes of different declared types",
                r#"{"kind":{"DataType":"String","StringValue":"order"},
                    "count":{"DataType":"Number","StringValue":"7"}}"#,
                Some(&[
                    ("count", "Number", Some("7"), None),
                    ("kind", "String", Some("order"), None),
                ]),
            ),
            (
                // `YmluYXJ5` is the base64 of `binary`.
                "a binary value, stated as the base64 this wire carries a blob in",
                r#"{"blob":{"DataType":"Binary","BinaryValue":"YmluYXJ5"}}"#,
                Some(&[("blob", "Binary", None, Some(b"binary"))]),
            ),
            ("an empty map", "{}", Some(&[])),
            ("a value that is no object", r#"["kind"]"#, None),
            ("a value that is no JSON document", "not a document", None),
            (
                "an entry stating no DataType, which the structure requires",
                r#"{"kind":{"StringValue":"order"}}"#,
                None,
            ),
            (
                "an entry whose blob is not base64",
                r#"{"blob":{"DataType":"Binary","BinaryValue":"not base64!"}}"#,
                None,
            ),
        ];
        for (case, mapped, expected) in rows {
            let read = attributes(mapped, MESSAGE_ATTRIBUTES);
            let Some(expected) = expected else {
                assert!(
                    matches!(read, Err(Unperformed::NotPerformed(_))),
                    "case {case:?}: expected no argument at all, got {read:?}"
                );
                continue;
            };
            let read = read.unwrap_or_else(|reported| {
                panic!("case {case:?}: expected the map to be read, got {reported:?}")
            });
            /// One entry as this case compares it: the name, the declared type, and the two
            /// values a mapped attribute can carry.
            type Stated = (String, String, Option<String>, Option<Vec<u8>>);
            let stated: Vec<Stated> = read
                .iter()
                .map(|(name, attribute)| {
                    (
                        name.clone(),
                        attribute.data_type.clone(),
                        attribute.string_value.clone(),
                        attribute.binary_value.clone(),
                    )
                })
                .collect();
            // Compared in NAME order: a map is unordered, so which entries it states is the
            // rule and the order they are read in is not.
            let mut stated = stated;
            stated.sort();
            let wanted: Vec<Stated> = expected
                .iter()
                .map(|(name, data_type, string_value, binary_value)| {
                    (
                        (*name).to_string(),
                        (*data_type).to_string(),
                        string_value.map(str::to_string),
                        binary_value.map(<[u8]>::to_vec),
                    )
                })
                .collect();
            assert_eq!(
                stated, wanted,
                "case {case:?}: expected {wanted:?}, got {stated:?}"
            );
        }
    }

    /// RULE: a mapped LIST parameter is read as the JSON list that member is, and a value that
    /// is no list names ONE entry — the single-entry case of the same member.
    #[test]
    fn a_mapped_name_list_is_read_as_the_list_the_member_is() {
        // Rows differ along the FORM of the value: nothing mapped, a list of one, a list of
        // two, an empty list, a bare name, and a list carrying a value that is no string.
        let rows: &[(&str, Option<&str>, &[&str])] = &[
            ("nothing mapped", None, &[]),
            ("a list of one name", Some(r#"["All"]"#), &["All"]),
            (
                "a list of two names",
                Some(r#"["SentTimestamp","SenderId"]"#),
                &["SentTimestamp", "SenderId"],
            ),
            ("an empty list", Some("[]"), &[]),
            ("a bare name", Some("All"), &["All"]),
            ("a list carrying a number", Some("[7]"), &["7"]),
        ];
        for (case, mapped, expected) in rows {
            let read = names(*mapped);
            assert_eq!(
                read, *expected,
                "case {case:?}: expected {expected:?}, got {read:?}"
            );
        }
    }

    /// RULE: the fault document is the serving interface's own `ErrorResponse` envelope — the
    /// fault side, the class and the sentence inside the `Error`, beside the `RequestId` — in
    /// that interface's namespace, with every value written as the document's TEXT, so a value
    /// the refused service stated cannot break the envelope.
    #[test]
    fn the_fault_envelope_states_the_refusal_the_service_stated() {
        let stated = query_fault(StatedFault {
            fault: "Sender",
            code: "AccessDenied",
            message: "User: a is not authorized to perform: sqs:sendmessage on resource: b",
            request: Some("27daac76-34dd-47df-bd01-1f6e873584a0"),
        });
        for fragment in [
            &format!("<ErrorResponse xmlns=\"{SQS_QUERY_NAMESPACE}\">"),
            "<Type>Sender</Type>",
            "<Code>AccessDenied</Code>",
            "<Message>User: a is not authorized to perform: sqs:sendmessage on resource: \
             b</Message>",
            "<RequestId>27daac76-34dd-47df-bd01-1f6e873584a0</RequestId>",
        ] {
            assert!(
                stated.contains(fragment),
                "case a stated refusal: expected {fragment:?} in {stated:?}"
            );
        }

        // A refusal naming no request is named by a freshly minted id, the way an answer that
        // names none is.
        let unnamed = query_fault(StatedFault {
            fault: "Receiver",
            code: "InternalFailure",
            message: "",
            request: None,
        });
        let named = envelope_request_id(&unnamed)
            .unwrap_or_else(|| panic!("case a refusal naming no request: no id in {unnamed:?}"));
        assert!(
            ::service_common::query_error_envelope::is_request_id(&named),
            "case a refusal naming no request: expected the form every AWS request id carries, \
             got {named:?}"
        );

        // And a class or sentence carrying the characters XML makes markup of reaches the
        // document escaped, so the envelope still carries one `Code` and one `Message`.
        let hostile = query_fault(StatedFault {
            fault: "Sender",
            code: "</Code><Code>Oops",
            message: "a<b&c\"d'e>f",
            request: Some("</RequestId><RequestId>x"),
        });
        assert_eq!(
            hostile.matches("<Code>").count(),
            1,
            "case a hostile refusal: expected one Code element, got {hostile:?}"
        );
        assert!(
            !hostile.contains("a<b&c"),
            "case a hostile refusal: expected the sentence as text, got {hostile:?}"
        );
    }

    /// The id one fault envelope names the request by.
    fn envelope_request_id(envelope: &str) -> Option<String> {
        let opened = "</Error><RequestId>";
        let start = envelope.find(opened)? + opened.len();
        let rest = envelope.get(start..)?;
        let end = rest.find("</RequestId>")?;
        rest.get(..end).map(str::to_string)
    }

    /// The id one envelope's `ResponseMetadata` names the request by.
    fn request_id_of(envelope: &str) -> Option<String> {
        let opened = "<ResponseMetadata><RequestId>";
        let start = envelope.find(opened)? + opened.len();
        let rest = envelope.get(start..)?;
        let end = rest.find("</RequestId>")?;
        rest.get(..end).map(str::to_string)
    }
}
