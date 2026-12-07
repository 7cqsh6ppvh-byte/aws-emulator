// SPDX-License-Identifier: CC0-1.0

//! The DEVICE half of this data plane: the routes AWS serves to a THING's own client, which
//! names no service and presents no SigV4 credential, and the authorization decision that
//! half is answered by.
//!
//! # Who such a request is from
//!
//! AWS publishes ONE host for an account's data endpoint and serves these REST routes on it
//! to two different callers. An API caller signs its request with a credential of the
//! account, so the request names this service in its SigV4 credential scope and is governed
//! by that identity's IAM policies ([`super::authorization`]). A DEVICE presents no
//! credential at all: the X.509 client certificate of the mutual-TLS connection is the
//! principal, and the request is governed by the IoT POLICIES attached to that principal —
//! the documents `AttachPolicy` records against a certificate, which "grant a device
//! permissions to connect, publish and subscribe".
//!
//! Such a request therefore carries NONE of the three signals the framework resolves a
//! service from — no credential scope, no `X-Amz-Target`, and an address that names no
//! service (the account's data endpoint is a `host:port` here, as everything this emulator
//! publishes is) — so the front door claims it for nobody and answers it as a request that
//! addresses no service at all. That is a routing answer about the emulator's shape, not an
//! answer about the call: the client cannot tell a publish it was refused from a URL it got
//! wrong, and a restriction the account wrote into an IoT policy is never applied to traffic
//! because the traffic never reaches this plane.
//!
//! Those same two facts are what tells the two callers apart ([`is_device_call`]): a request
//! that names a service — by its credential scope, by an RPC target or by the endpoint HOST
//! it addressed, which is how this emulator addresses its own in-process calls — is an API
//! call, whatever it signs with.
//!
//! # The two halves of the rule
//!
//! 1. **WHICH service answers.** AWS dispatches a REST request by its HTTP ROUTE when the
//!    request carries nothing that names a service, and examines the credential afterwards —
//!    the rule [`::service_common::anonymous_route_claim`] states for this tree. So this
//!    plane claims a request that names no service and addresses a route its OWN model binds
//!    ([`claims_device_route`]), including a route whose last element is a hierarchical MQTT
//!    topic name ([`super::topic_routes`]). A request naming another service is still that
//!    service's, and a method and URI this model binds no route for is still nobody's.
//! 2. **WHETHER it may do what it asks.** A device call is authorized against the IoT
//!    policies IN EFFECT for the principal its connection presents, evaluated in the context
//!    that connection answers for ([`authorized`]) — the registry's own evaluation
//!    ([`::service_com_amazonaws_iot_awsiotservice::state::policy_evaluation`]), so this
//!    plane's decision about a document and `TestAuthorization`'s answer about the same
//!    document cannot disagree. A call no policy in effect allows is refused HTTP 403 in the
//!    envelope this plane answers every refused call in
//!    ([`super::authorization::refusal_response`]) and performs nothing: no message is
//!    published, no rule runs and no shadow moves.
//!
//! A statement whose `Condition` names a key the connection does NOT answer for — the
//! interface VPC endpoint a request arrived through, for a request that arrived through none
//! — decides nothing either way, so it neither grants the call nor refuses it and the call
//! falls to the default deny. That reading is the registry's
//! ([`::service_com_amazonaws_iot_awsiotservice::state::policy_evaluation::SimulatedConnection`]),
//! stated there once for every IoT authorization question.
//!
//! # What the connection presents
//!
//! [`presented_principal`] is the one place this plane asks WHO a device call is from. The
//! principal of a mutual-TLS device call is the client certificate presented in the
//! handshake, and this emulator's TLS is terminated by the core with a server configuration
//! built for no client authentication: no certificate is requested, none is presented, and
//! nothing of the handshake reaches a handler. So a device call presents no principal here,
//! no policy is in effect for it, and every such call is refused — which is also what AWS
//! answers a data-plane request it can authenticate nobody for.
//!
//! # Which layer reaches such a call first
//!
//! The emulator's authentication layer runs between the claim and the operation, so with
//! request authentication on it reaches a device call before the authorization gate does and
//! refuses it as a caller that presented no credential to resolve. Its verdict is about SigV4,
//! which a device call carries by design, so that refusal is worded as this plane's own
//! authorization refusal too ([`DeviceCallDefinition`]). Either way the caller reads the same
//! answer and the call performs nothing.

use ::http::request::Parts;
use ::service_com_amazonaws_iot_awsiotservice::state as registry;
use ::smithy_server_runtime::ErasedServiceDefinition;

use registry::policy_evaluation::{
    evaluate_authorization, AuthorizationDecision, PolicyInEffect, SimulatedConnection,
    AUTH_DECISION_ALLOWED,
};

/// How a refusal names the principal of a call whose connection presented no certificate:
/// there is no identity to name, and nothing of the request is quoted back.
const NO_PRINCIPAL: &str = "a device whose connection presented no certificate";

/// Whether this plane claims `parts` as a DEVICE call: the request names no service at all,
/// and this model binds a route for its method and URI.
///
/// The first half of the rule in the [module docs](self). It is not authentication and opens
/// no surface: `Service::can_handle` only decides WHICH service's model, protocol and
/// envelope answer a request, and every request it claims is still authorized
/// ([`authorized`]) before any operation of this plane runs.
#[must_use]
pub fn claims_device_route(parts: &Parts, definition: &dyn ErasedServiceDefinition) -> bool {
    if ::emulator_server::resolve_route_key(parts).is_some() {
        // The request names a service. Whichever service that is, this rule does not decide:
        // a request that names one is claimed by its routing key, exactly as before.
        return false;
    }
    modeled_route(parts, definition).is_some()
}

/// The operation this model binds for `parts`, reading the request's line the way the WALK
/// will read it: as it arrived, else with the hierarchical MQTT topic it names collapsed into
/// the one path segment the model's own label stands at ([`super::topic_routes`]).
///
/// `None` for a method and URI this model binds no route for.
fn modeled_route(parts: &Parts, definition: &dyn ErasedServiceDefinition) -> Option<String> {
    if let Some(operation) = ::service_common::modeled_operation(parts, definition) {
        return Some(operation);
    }
    let collapsed = super::topic_routes::collapsed_target(parts.method.as_str(), &target(parts))?;
    ::service_common::modeled_operation(&rewritten(parts, &collapsed)?, definition)
}

/// The request target `parts` carries, as the request line wrote it: the path and the query,
/// which is what a route is read off.
fn target(parts: &Parts) -> String {
    match parts.uri.query() {
        Some(query) => format!("{}?{query}", parts.uri.path()),
        None => parts.uri.path().to_string(),
    }
}

/// `parts` addressing `target` instead, with its method and every field carried over — the
/// probe a route is resolved from, never a request anything is served from.
///
/// `None` for a target that does not parse, which addresses no route of this plane.
fn rewritten(parts: &Parts, target: &str) -> Option<Parts> {
    let mut built = ::http::Request::builder()
        .method(parts.method.clone())
        .uri(target);
    for (name, value) in parts.headers.iter() {
        built = built.header(name, value);
    }
    Some(built.body(()).ok()?.into_parts().0)
}

/// Whether `parts` is a DEVICE call: NOTHING in it names a service — no SigV4 credential
/// scope, no `X-Amz-Target` and a host that names none — and it presents no SigV4 credential
/// at all, so it speaks for no identity of the account and AWS authenticates it by the client
/// certificate of its connection instead.
///
/// The same two facts [`claims_device_route`] claims such a request on, so the half of this
/// plane a request is CLAIMED as is the half it is DECIDED as: a request that named a service
/// — including one of this emulator's own in-process calls, which address a service by its
/// endpoint host — is an API call whatever it signs with, and is decided by the identity
/// policies of the caller it presents ([`super::authorization`]).
///
/// Read through the tree's own readers of what a request presented
/// ([`::service_common::sigv4_presentation`]) and of which host it addressed
/// ([`::service_common::data_plane_addressing`]), so this plane reads a request exactly as the
/// front door does. Only presence is read: whether a presented credential VERIFIES is the
/// authentication layer's to decide, never this plane's.
#[must_use]
pub fn is_device_call(parts: &Parts) -> bool {
    let header = |name: &::http::HeaderName| {
        parts
            .headers
            .get(name)
            .and_then(|value| value.to_str().ok())
    };
    let host = ::service_common::data_plane_addressing::addressed_authority_of(
        parts.uri.authority().map(::http::uri::Authority::as_str),
        header(&::http::header::HOST),
    );
    names_no_service(
        header(&::http::header::AUTHORIZATION),
        parts.headers.get(TARGET_HEADER).is_some(),
        host,
        parts.uri.query(),
    )
}

/// [`is_device_call`] over the runtime-API request the error renderers are handed, which
/// carries its target as one string rather than as a parsed URI.
#[must_use]
pub fn request_is_a_device_call(req: &::aws_smithy_runtime_api::http::Request) -> bool {
    let host = ::service_common::data_plane_addressing::addressed_host(
        req.uri(),
        req.headers().get(::http::header::HOST.as_str()),
    );
    names_no_service(
        req.headers().get(::http::header::AUTHORIZATION.as_str()),
        req.headers().get(TARGET_HEADER).is_some(),
        host.as_deref(),
        req.uri().split_once('?').map(|(_target, query)| query),
    )
}

/// The header an RPC protocol names its service and operation in, which is one of the three
/// signals the front door resolves a service from.
const TARGET_HEADER: &str = "x-amz-target";

/// The one reading both forms above apply: nothing in the request names a service, and nothing
/// in it offers a SigV4 credential to resolve.
fn names_no_service(
    authorization: Option<&str>,
    names_a_target: bool,
    host: Option<&str>,
    query: Option<&str>,
) -> bool {
    !::service_common::sigv4_presentation::presents_a_credential(authorization, query)
        && !names_a_target
        && !host.is_some_and(::service_common::data_plane_addressing::names_a_service)
}

/// WHO a device call is from: the IoT principal its connection presents, as the attachment
/// relation keys the policies in effect for it by.
///
/// `None` for a connection that presents none, which is every connection this emulator
/// terminates: see the [module docs](self) — the core's TLS requests no client certificate, so
/// no certificate is presented and nothing of the handshake reaches a handler. Nothing of the
/// REQUEST is read as a principal: a device's identity is what it proved in the handshake, and
/// a value a caller wrote into a header or a path proves nothing.
#[must_use]
pub fn presented_principal(_parts: &Parts) -> Option<String> {
    None
}

/// One refused device call: why the policies in effect refused it, for this plane's own log.
///
/// Nothing of it reaches the caller — a refused call is answered the envelope
/// [`super::authorization::refusal_response`] writes, which states no reason at all.
#[derive(Debug, Clone)]
pub struct Denial {
    /// Who was refused, which action on which resource, the decision the policies in effect
    /// came to, and any condition key the connection could not be asked for.
    pub reason: String,
}

/// Whether the IoT policies in effect let the principal this device call presents perform
/// `operation` on `resource`.
///
/// `operation` is the operation's own name ([`smithy_server_runtime::Operation::NAME`]) and
/// `resource` the ARN the request ADDRESSES
/// ([`super::authorization::judged_resource`]) — the same action and the same resource the
/// IAM decision is taken over for a signed call, because an IoT policy grants a device
/// `iot:Publish` on a `topic/<topic>` ARN exactly as an identity policy grants an API caller
/// the same action on the same resource.
///
/// `Ok(())` only for a call a policy in effect allows and none explicitly denies. Taken BEFORE
/// the operation runs, so a refused call reads and writes nothing.
pub fn authorized<Eng: Send + Sync + 'static>(
    engine: &Eng,
    parts: &Parts,
    operation: &str,
    resource: &str,
) -> Result<(), Denial> {
    let action = format!("{}:{operation}", super::authorization::ACTION_PREFIX);
    let principal = presented_principal(parts);
    // The policies IN EFFECT for that principal: the attachment relation's, read from the
    // registry that owns it over the same shared engine, so a document attached a moment ago
    // decides the next call and detaching it lifts that decision again. A connection
    // presenting no principal has no attachment to read, and an engine vending no registry
    // holds no policy at all — in both cases nothing is in effect.
    let scope: Vec<String> = principal.iter().cloned().collect();
    let policies = match registry::service_state(engine) {
        Some(state) => state.lock().policies_in_effect(&scope, &[], &[]),
        None => Vec::new(),
    };
    let decision = decided(&policies, &action, resource, parts);
    if decision.decision == AUTH_DECISION_ALLOWED {
        return Ok(());
    }
    Err(Denial {
        reason: refused_reason(principal.as_deref(), &action, resource, &decision),
    })
}

/// What `policies` decide about one device call: the registry's own evaluation of those
/// documents against `(action, resource)`, in the context the arriving connection answers for
/// ([`arrival_context`]).
///
/// Separated from the store lookup above so the decision is a function of the documents, the
/// call and the connection alone.
#[must_use]
pub fn decided(
    policies: &[PolicyInEffect],
    action: &str,
    resource: &str,
    parts: &Parts,
) -> AuthorizationDecision {
    evaluate_authorization(
        policies,
        Some(action),
        &[resource.to_string()],
        &arrival_context(parts),
    )
}

/// The condition context one device call is decided in: the keys the arriving connection
/// ANSWERS for, which the registry reads off the request itself — the address the call was
/// made from, and no MQTT client id, because an HTTPS device call opens no MQTT session to
/// name one.
///
/// Every other key is one this connection cannot be asked for, which leaves a statement
/// conditioned on it undecidable rather than failed — the registry's reading, stated there
/// once ([`SimulatedConnection`]).
fn arrival_context(parts: &Parts) -> SimulatedConnection {
    SimulatedConnection::of(None, parts)
}

/// The sentence this plane logs a refused device call with: the principal, the action, the
/// resource, the decision and any condition key the connection could not be asked for.
fn refused_reason(
    principal: Option<&str>,
    action: &str,
    resource: &str,
    decision: &AuthorizationDecision,
) -> String {
    let principal = principal.unwrap_or(NO_PRINCIPAL);
    let verdict = decision.decision;
    let mut reason =
        format!("{principal} is not authorized to perform: {action} on resource: {resource} ({verdict})");
    if !decision.missing_context_values.is_empty() {
        let keys = decision.missing_context_values.join(", ");
        reason.push_str(&format!("; the connection answers for no {keys}"));
    }
    reason
}

/// This plane's model-derived half with the FRONT DOOR's refusal of a device call answered as
/// this plane's own authorization refusal.
///
/// The emulator's authentication layer runs between the claim and the operation — it verifies
/// every signature, and a service never checks one itself — so with request authentication on
/// it reaches a device call BEFORE the authorization gate does and refuses it as a caller that
/// presented no credential to resolve. That verdict is about SigV4, and a device call presents
/// no SigV4 credential by design: AWS authenticates it by the client certificate of its
/// connection and answers it on AUTHORIZATION grounds. So the refusal of such a call is worded
/// here as the one answer this plane gives a call it is not authorized to perform
/// ([`super::authorization::refusal_response`]) — the same answer the gate gives it when the
/// layer is off, so which layer reaches it first does not change what the caller reads.
///
/// Nothing else is restated: identity, the routing table, the protocol, every other rendering
/// and the refusal of a call that DID present a credential come from the wrapped definition
/// untouched. Generic over that definition rather than over an engine, so this module names no
/// engine type.
pub struct DeviceCallDefinition<D> {
    inner: D,
}

impl<D: ::smithy_server_runtime::ErasedServiceDefinition> DeviceCallDefinition<D> {
    /// Wrap this plane's definition.
    pub fn new(inner: D) -> Self {
        Self { inner }
    }
}

impl<D: ::smithy_server_runtime::ErasedServiceDefinition>
    ::smithy_server_runtime::ErasedServiceDefinition for DeviceCallDefinition<D>
{
    fn identity(&self) -> &::smithy_server_runtime::ServiceIdentity {
        self.inner.identity()
    }

    fn protocol(&self) -> &dyn ::smithy_server_runtime::ServerHttpProtocol {
        self.inner.protocol()
    }

    fn routing_table(&self) -> &::smithy_server_runtime::OperationRoutingTable {
        self.inner.routing_table()
    }

    fn routing_error_response(
        &self,
        req: &::aws_smithy_runtime_api::http::Request,
    ) -> ::aws_smithy_runtime_api::http::Response {
        self.inner.routing_error_response(req)
    }

    fn framework_error_response(
        &self,
        error: ::aws_smithy_schema_server::ProtocolError,
        req: &::aws_smithy_runtime_api::http::Request,
    ) -> ::aws_smithy_runtime_api::http::Response {
        self.inner.framework_error_response(error, req)
    }

    fn refusal_response(
        &self,
        error: ::aws_smithy_schema_server::ProtocolError,
        chosen: Option<::smithy_server_runtime::Refused>,
        req: &::aws_smithy_runtime_api::http::Request,
    ) -> ::aws_smithy_runtime_api::http::Response {
        let unauthenticated = matches!(
            error,
            ::aws_smithy_schema_server::ProtocolError::Unauthenticated { .. }
        );
        if unauthenticated && request_is_a_device_call(req) {
            return super::authorization::refusal_response();
        }
        self.inner.refusal_response(error, chosen, req)
    }

    fn wire_protocol(
        &self,
        req: &::aws_smithy_runtime_api::http::Request,
    ) -> ::smithy_server_runtime::WireProtocol<'_> {
        self.inner.wire_protocol(req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::serde_json::json;
    use registry::policy_evaluation::{AUTH_DECISION_EXPLICIT_DENY, AUTH_DECISION_IMPLICIT_DENY};

    /// One policy in effect, under `name`, carrying `document`.
    fn in_effect(name: &str, document: ::serde_json::Value) -> PolicyInEffect {
        PolicyInEffect {
            policy_name: name.to_string(),
            policy_arn: ::emulator_server::emulator_arn("iot", REGION, &format!("policy/{name}")),
            document: document.to_string(),
        }
    }

    /// The Region the ARNs these cases name belong to.
    const REGION: &str = "us-east-1";

    /// The request a device makes: `POST /topics/<topic>` with no credential of any kind.
    fn device_request(topic: &str) -> Parts {
        ::http::Request::builder()
            .method("POST")
            .uri(format!("/topics/{topic}"))
            .header("host", "127.0.0.1:9297")
            .body(())
            .expect("a well-formed request")
            .into_parts()
            .0
    }

    /// The ARN a publication to `topic` is judged against, as the gate reads it off the
    /// request line.
    fn topic_arn(topic: &str) -> String {
        super::super::authorization::judged_resource(REGION, "Publish", &format!("/topics/{topic}"))
    }

    /// A publish statement, optionally conditioned.
    fn publish_statement(
        effect: &str,
        resource: &str,
        condition: Option<::serde_json::Value>,
    ) -> ::serde_json::Value {
        let mut statement = json!({
            "Effect": effect,
            "Action": "iot:Publish",
            "Resource": resource,
        });
        if let Some(condition) = condition {
            statement["Condition"] = condition;
        }
        json!({ "Version": "2012-10-17", "Statement": [statement] })
    }

    /// RULE: a device call is allowed only by a policy in effect whose statement is about the
    /// action and the resource it addresses AND whose every condition clause the arriving
    /// connection can be asked for; an explicit `Deny` refuses it, and a grant conditioned on
    /// a key the connection answers for nothing — the interface VPC endpoint a request
    /// arrived through, for a call that arrived through none — decides nothing, so the call
    /// falls to the default deny and the key is what the decision reports.
    ///
    /// The rows span what the rule generalises over: whether any policy is in effect at all,
    /// the effect a statement states, whether its resource element is about the topic the
    /// request addresses, and the kind of condition clause it carries — none, one over a key
    /// the connection answers for (satisfied and not), one over a key it cannot be asked for,
    /// and its negated and `IfExists` spellings.
    #[test]
    fn only_a_decidable_grant_about_the_call_authorizes_a_device_publish() {
        let topic = "fleet/telemetry";
        let addressed = topic_arn(topic);
        let elsewhere = topic_arn("another/topic");
        let endpoint = json!({ "StringEquals": { "aws:SourceVpce": "vpce-0a1b2c3d4e5f67890" } });
        // The address every connection to this emulator is made from, which the registry
        // answers `aws:SourceIp` with for a request nothing forwarded.
        let loopback = json!({ "IpAddress": { "aws:SourceIp": "127.0.0.1/32" } });
        // (case, the policies in effect, the decision, the keys the decision reports)
        let rows: Vec<(&str, Vec<PolicyInEffect>, &str, Vec<String>)> = vec![
            (
                "no policy in effect, which is what a connection presenting no principal has",
                Vec::new(),
                AUTH_DECISION_IMPLICIT_DENY,
                Vec::new(),
            ),
            (
                "an unconditional grant of the publish",
                vec![in_effect("open", publish_statement("Allow", &addressed, None))],
                AUTH_DECISION_ALLOWED,
                Vec::new(),
            ),
            (
                "a grant of the publish on another topic",
                vec![in_effect("elsewhere", publish_statement("Allow", &elsewhere, None))],
                AUTH_DECISION_IMPLICIT_DENY,
                Vec::new(),
            ),
            (
                "an explicit deny beside a grant",
                vec![
                    in_effect("open", publish_statement("Allow", &addressed, None)),
                    in_effect("shut", publish_statement("Deny", &addressed, None)),
                ],
                AUTH_DECISION_EXPLICIT_DENY,
                Vec::new(),
            ),
            (
                "a grant pinned to the interface VPC endpoint the call did not arrive through",
                vec![in_effect(
                    "pinned",
                    publish_statement("Allow", &addressed, Some(endpoint)),
                )],
                AUTH_DECISION_IMPLICIT_DENY,
                vec!["aws:SourceVpce".to_string()],
            ),
            (
                "the same grant spelled with the absence-tolerant suffix",
                vec![in_effect(
                    "pinned-if-exists",
                    publish_statement(
                        "Allow",
                        &addressed,
                        Some(json!({
                            "StringEqualsIfExists": {
                                "aws:SourceVpce": "vpce-0a1b2c3d4e5f67890",
                            },
                        })),
                    ),
                )],
                AUTH_DECISION_IMPLICIT_DENY,
                vec!["aws:SourceVpce".to_string()],
            ),
            (
                "a grant pinned away from an endpoint, over the same unanswerable key",
                vec![in_effect(
                    "not-pinned",
                    publish_statement(
                        "Allow",
                        &addressed,
                        Some(json!({
                            "StringNotEquals": { "aws:SourceVpce": "vpce-0a1b2c3d4e5f67890" },
                        })),
                    ),
                )],
                AUTH_DECISION_IMPLICIT_DENY,
                vec!["aws:SourceVpce".to_string()],
            ),
            (
                "a grant pinned to the address the call was made from",
                vec![in_effect(
                    "from-here",
                    publish_statement("Allow", &addressed, Some(loopback)),
                )],
                AUTH_DECISION_ALLOWED,
                Vec::new(),
            ),
            (
                "a grant pinned to another address",
                vec![in_effect(
                    "from-elsewhere",
                    publish_statement(
                        "Allow",
                        &addressed,
                        Some(json!({ "IpAddress": { "aws:SourceIp": "10.0.0.0/8" } })),
                    ),
                )],
                AUTH_DECISION_IMPLICIT_DENY,
                Vec::new(),
            ),
        ];

        let parts = device_request(topic);
        for (case, policies, expected, reported) in rows {
            let decision = decided(&policies, "iot:Publish", &addressed, &parts);
            assert_eq!(
                decision.decision, expected,
                "case {case:?}: expected {expected}, got {decision:?}"
            );
            assert_eq!(
                decision.missing_context_values, reported,
                "case {case:?}: expected the decision to report {reported:?}, got {:?}",
                decision.missing_context_values
            );
        }
    }

    /// One row of the reading below: what a request carried, and whether it is a device call.
    struct Presented {
        case: &'static str,
        /// The `Authorization` header, where SigV4's header presentation carries a credential.
        authorization: Option<&'static str>,
        /// The `X-Amz-Target`, where an RPC protocol names its service.
        target: Option<&'static str>,
        /// The `Host` the request addressed.
        host: Option<&'static str>,
        /// The query, where SigV4's presigned presentation carries a credential.
        query: &'static str,
        /// Whether this request is a device call.
        device: bool,
    }

    /// RULE: a device call is one NOTHING in which names a service — no SigV4 credential
    /// scope, no `X-Amz-Target` and a host that names none — and which presents no credential
    /// at all. Everything else is an API call, decided by the identity policies of the caller
    /// it presents.
    ///
    /// The rows span the three signals the front door resolves a service from and both of
    /// SigV4's presentations: a credential in a header and in a presigned query, an RPC
    /// target, the endpoint host a service is named by (which is how this emulator addresses
    /// its own in-process calls), the address a device dials the account's data endpoint at,
    /// and an `Authorization` naming another scheme entirely.
    #[test]
    fn a_call_naming_no_service_and_presenting_no_credential_is_a_device_call() {
        let rows: &[Presented] = &[
            Presented {
                case: "nothing naming a service at all",
                authorization: None,
                target: None,
                host: None,
                query: "",
                device: true,
            },
            Presented {
                case: "the address a device dials the data endpoint at",
                authorization: None,
                target: None,
                host: Some("127.0.0.1:9297"),
                query: "?qos=1&retain=true",
                device: true,
            },
            Presented {
                case: "the endpoint host of this service, which names it",
                authorization: None,
                target: None,
                host: Some("iotdata.us-east-1.amazonaws.com"),
                query: "",
                device: false,
            },
            Presented {
                case: "the endpoint host of another service",
                authorization: None,
                target: None,
                host: Some("iot.us-east-1.amazonaws.com"),
                query: "",
                device: false,
            },
            Presented {
                case: "a header-signed call",
                authorization: Some(
                    "AWS4-HMAC-SHA256 Credential=AKID/20260101/us-east-1/iotdata/aws4_request, \
                     SignedHeaders=host, Signature=0000",
                ),
                target: None,
                host: Some("127.0.0.1:9297"),
                query: "",
                device: false,
            },
            Presented {
                case: "a presigned call, whose credential travels in the query",
                authorization: None,
                target: None,
                host: Some("127.0.0.1:9297"),
                query: "?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=AKID%2F20260101%2Fus-east-1%2Fiotdata%2Faws4_request",
                device: false,
            },
            Presented {
                case: "a call naming an RPC target",
                authorization: None,
                target: Some("IotMoonrakerService.Publish"),
                host: Some("127.0.0.1:9297"),
                query: "",
                device: false,
            },
            Presented {
                case: "a header naming another scheme entirely",
                authorization: Some("Basic aGk6dGhlcmU="),
                target: None,
                host: Some("127.0.0.1:9297"),
                query: "",
                device: true,
            },
        ];
        for row in rows {
            let mut built = ::http::Request::builder()
                .method("POST")
                .uri(format!("/topics/telemetry{}", row.query));
            if let Some(authorization) = row.authorization {
                built = built.header("authorization", authorization);
            }
            if let Some(target) = row.target {
                built = built.header(TARGET_HEADER, target);
            }
            if let Some(host) = row.host {
                built = built.header("host", host);
            }
            let parts = built
                .body(())
                .expect("a well-formed request")
                .into_parts()
                .0;
            let answered = is_device_call(&parts);
            let (case, expected) = (row.case, row.device);
            assert_eq!(
                answered, expected,
                "case {case:?}: expected is_device_call to be {expected}, got {answered}"
            );
        }
    }
}
