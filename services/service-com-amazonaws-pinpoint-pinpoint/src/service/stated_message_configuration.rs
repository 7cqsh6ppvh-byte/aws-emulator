// SPDX-License-Identifier: CC0-1.0

//! The message configuration a direct send does NOT state.
//!
//! A direct send carries its message content in the `MessageConfiguration` member of its
//! payload, which this model marks `@required` together with `@clientOptional`
//! (`smithy_query(query="shape",shape="MessageRequest,SendUsersMessageRequest")` shows
//! both traits on that member of both send payloads): the member is not one the service
//! requires of a request. A send that states none is served — every destination's outcome
//! is computed from the application's state exactly as it is for a send that states one,
//! and a destination whose channel the application has not enabled still reports that
//! inside the send's own 200 — whereas the framework refuses an absent `@required` body
//! member before any handler runs, so the send would never be resolved at all.
//!
//! [`MessageConfigurationOptional`] closes that gap at the one layer in front of every
//! operation: a send stating no message configuration is served as the send that states
//! an EMPTY one, which is the same request to this service — a configuration with no
//! message for any channel is exactly what "no message content was stated" means to every
//! per-destination outcome, so nothing downstream has to ask whether the member was there.
//!
//! Nothing else is touched: the member is supplied only on the payload of an operation
//! whose model declares it ([`DIRECT_SEND_OPERATIONS`]), only when the body states none,
//! and a body that is not a JSON object or a request whose body cannot be replayed is
//! handed on exactly as it arrived.

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_types::body::SdkBody;
use serde_json::{Map, Value};
use smithy_server_runtime::{BoxFuture, ErasedOperation, OperationContext, Service};

/// The operations whose payload states the message configuration of a direct send, by the
/// routing key this service's table names them under.
///
/// Both state it in the same member of the same shape (`DirectMessageConfiguration`), so
/// the rule is one rule over both rather than one operation's special case.
const DIRECT_SEND_OPERATIONS: [&str; 2] = ["SendMessages", "SendUsersMessages"];

/// The member those payloads state it in.
const MESSAGE_CONFIGURATION: &str = "MessageConfiguration";

/// One layer of operations served with the message configuration of a direct send
/// supplied where the request states none (see the module docs).
///
/// Wraps the one wrapper this service already serves every operation through rather than
/// one operation, so the rule cannot hold for some sends and not others, and it is applied
/// before the request is deserialized — which is where the member's absence would
/// otherwise be refused.
pub struct MessageConfigurationOptional<O> {
    operation: O,
}

impl<O> MessageConfigurationOptional<O> {
    /// Serve `operation` with that member supplied.
    pub const fn new(operation: O) -> Self {
        Self { operation }
    }
}

impl<O: ErasedOperation> ErasedOperation for MessageConfigurationOptional<O> {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            let supplied = states_a_direct_send(svc, req)
                .then(|| with_message_configuration_stated(req))
                .flatten();
            let served = supplied.as_ref().unwrap_or(req);
            self.operation.run(svc, served, ctx).await
        })
    }

    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // Wrapping an operation must not change which schemes sign it: the wrapped
        // layer's answer is the modelled operation's own.
        self.operation.auth_schemes()
    }
}

/// Whether `req` is addressed at an operation whose payload states the message
/// configuration of a direct send, read the way the router routes the request: the key the
/// protocol THIS request is served in resolves.
fn states_a_direct_send(svc: &dyn Service, req: &RtRequest) -> bool {
    svc.definition()
        .wire_protocol(req)
        .protocol()
        .routing_key(req)
        .is_ok_and(|key| DIRECT_SEND_OPERATIONS.contains(&key))
}

/// `req` with the message configuration member supplied as an empty one, or `None` when
/// there is nothing to supply: the body already states it, it is not a JSON object, or it
/// cannot be read or replayed at all.
fn with_message_configuration_stated(req: &RtRequest) -> Option<RtRequest> {
    let stated = req.body().bytes()?;
    let mut members: Map<String, Value> = ::serde_json::from_slice(stated).ok()?;
    if members.contains_key(MESSAGE_CONFIGURATION) {
        return None;
    }
    members.insert(
        MESSAGE_CONFIGURATION.to_string(),
        Value::Object(Map::new()),
    );
    let mut rebuilt = req.try_clone()?;
    let body = Value::Object(members).to_string();
    // The declared length belongs to the body it declares, so a request carrying one
    // carries the supplied body's length.
    if rebuilt.headers().get("content-length").is_some() {
        rebuilt
            .headers_mut()
            .insert("content-length", body.len().to_string());
    }
    *rebuilt.body_mut() = SdkBody::from(body);
    Some(rebuilt)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One request carrying `body` as its payload, as this layer is handed it.
    fn request(body: &str) -> RtRequest {
        let mut req = RtRequest::new(SdkBody::from(body.to_string()));
        req.headers_mut()
            .insert("content-length", body.len().to_string());
        req
    }

    /// The body of `req` as text.
    fn body_of(req: &RtRequest) -> String {
        String::from_utf8(req.body().bytes().expect("a replayable body").to_vec())
            .expect("a UTF-8 body")
    }

    /// RULE: a send that states no message configuration is served as one stating an empty
    /// configuration, and every member it DOES state is kept. The rows span what the rule
    /// generalises over: which other members the body states, a configuration already
    /// stated (with content and empty), and bodies this layer cannot read.
    #[test]
    fn a_send_stating_no_message_configuration_is_served_with_an_empty_one() {
        // (case, the body as sent, whether it is supplied)
        let rows: &[(&str, &str, bool)] = &[
            (
                "addresses alone",
                r#"{"Addresses": {"a": {"ChannelType": "GCM"}}}"#,
                true,
            ),
            ("endpoints alone", r#"{"Endpoints": {"e": {}}}"#, true),
            ("users alone", r#"{"Users": {"u": {}}}"#, true),
            ("no member at all", "{}", true),
            (
                "a configuration with content",
                r#"{"Addresses": {}, "MessageConfiguration": {"GCMMessage": {"Body": "b"}}}"#,
                false,
            ),
            (
                "a configuration already empty",
                r#"{"MessageConfiguration": {}}"#,
                false,
            ),
            ("a body that is not an object", r#"["Addresses"]"#, false),
            ("a body that is not JSON at all", "not-json", false),
        ];

        for (case, sent, expected) in rows {
            let supplied = with_message_configuration_stated(&request(sent));
            if !*expected {
                assert!(
                    supplied.is_none(),
                    "case {case:?}: expected the request read as it arrived, got {:?}",
                    supplied.as_ref().map(body_of)
                );
                continue;
            }
            let supplied = supplied
                .unwrap_or_else(|| panic!("case {case:?}: expected the member supplied"));
            let body = body_of(&supplied);
            let members: Map<String, Value> =
                ::serde_json::from_str(&body).expect("a JSON object body");
            assert_eq!(
                members.get(MESSAGE_CONFIGURATION),
                Some(&Value::Object(Map::new())),
                "case {case:?}: expected an empty configuration supplied, got {body}"
            );
            let sent_members: Map<String, Value> =
                ::serde_json::from_str(sent).expect("a JSON object body");
            for (member, value) in &sent_members {
                assert_eq!(
                    members.get(member),
                    Some(value),
                    "case {case:?}: expected every member sent to be kept, got {body}"
                );
            }
            assert_eq!(
                supplied.headers().get("content-length"),
                Some(body.len().to_string().as_str()),
                "case {case:?}: expected the supplied body's own length, got {body}"
            );
        }
    }
}
