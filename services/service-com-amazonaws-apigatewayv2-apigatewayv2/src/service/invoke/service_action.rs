// SPDX-License-Identifier: CC0-1.0

//! The FIRST-CLASS SERVICE ACTION an `AWS_PROXY` route names: an `IntegrationSubtype`
//! integration, performed.
//!
//! "Specifies the AWS service action to invoke" (`Integration$IntegrationSubtype`,
//! "Supported only for HTTP API AWS_PROXY integrations"). Such a route has no function
//! behind it and no backend to forward to: the gateway itself calls that action, with the
//! parameters the integration's `RequestParameters` map out of the request
//! ([`parameters`]), under the role its `CredentialsArn` names ([`credentials`]) — which is
//! the whole point of the subtype, a client publishing to another service with nothing in
//! between.
//!
//! Three parts, each held in exactly one place:
//!
//! 1. **which action** — the subtype, matched against the actions this emulator can perform
//!    ([`Action`]). The call is made THROUGH THE EMULATOR this service runs within, over the
//!    in-process transport `OperationContext::callback` hands a handler, so the action is
//!    served by the very service this emulator mounts: nothing is invented, no connection is
//!    opened, no name is resolved, and no part of the request is a destination — the
//!    endpoint each client is addressed to is built from the api's own Region alone.
//! 2. **with which parameters** — [`parameters::resolve`], the one reading of
//!    `RequestParameters` as the mapping it is. A parameter the integration maps and this
//!    emulator cannot carry into the action is NOT dropped: the request is answered as an
//!    integration that produced no response, because a call missing what the integration
//!    mapped onto it is not the call the api was configured to make. A parameter the action
//!    REQUIRES whose mapping expression THIS REQUEST carries no value for is the request's
//!    own fault rather than the gateway's, so it is refused as a bad request and no action is
//!    performed for it.
//! 3. **as whom** — [`credentials::integration_identity`], a session of the integration's
//!    role, which exists only where that role's own trust policy lets API Gateway assume it:
//!    a role this emulator's IAM holds and the gateway may not assume performs nothing at
//!    all, which is the "produced no response" class rather than a call made with some other
//!    credential. The service serving the action then authorizes it against the policies in
//!    force on that role, exactly as it authorizes any other signed request, so a role that
//!    does not hold the action's permission performs nothing and the route answers that
//!    service's own refusal rather than reporting a publication nobody made.
//!
//! What the CALLER is answered: the action's own answer, as the document that service
//! returned AND IN THE FORM THE INTERFACE THE ACTION WAS PERFORMED OVER STATES IT IN
//! ([`Performed`]) — a `200` carrying it, since the action is what the route exists to perform
//! and its answer is the only thing the gateway has to report. Which form that is belongs to
//! each action's own module, from what is recorded for its subtype, because it is a fact
//! about the api API Gateway performs the action over and not about this gateway: for
//! [`eventbridge`], [`kinesis`] and [`stepfunctions`] it is the JSON document that service's
//! protocol answers with, for
//! [`sqs`] the `{Action}Response` envelope the queue api's query interface answers with, and
//! for [`appconfig`] — whose action binds its result to the response's own payload — those
//! bytes under the media type that interface stated for them. An
//! action the service serving it
//! ANSWERED a refusal for is that refusal, RELAYED: that service's own status and the fault it
//! stated, in the form the interface the action was performed over states a FAULT in — which
//! is the same interface its answer is stated in, since one route cannot answer a success a
//! client parses and a refusal it cannot. For an interface whose wire carries the error
//! document as that service sent it, the document is relayed byte for byte, so the error shape
//! is named the way that service's wire names it and the text travels under the member its own
//! error shape declares ([`ServiceAnswer`]); for a QUERY interface, whose fault is the
//! `<ErrorResponse>` envelope, the class and sentence that service stated are restated in that
//! envelope ([`StatedFault`]). Either way nothing of the refusal is this gateway's wording:
//! the class, the sentence and the status are the serving service's own — which is what tells a
//! client a missing permission from a malformed parameter, read the way it would
//! read it calling the action itself. An action that reached no service at
//! all, or whose parameters
//! do not hold together, is the "integration produced no response" class [`super::dispatch`]
//! owns; one the REQUEST carried no required parameter for is that module's bad-request
//! class; and one that had not answered within the integration's own `TimeoutInMillis` is its
//! timeout class — the reason is logged, never told to the caller, which is what API Gateway
//! does.
//!
//! The subtypes performed here are the ones whose service this emulator mounts and whose
//! parameters are the action's own: [`appconfig`], [`eventbridge`], [`kinesis`], [`sqs`] and
//! [`stepfunctions`]. Any other
//! subtype is reported as an integration this emulator cannot perform, which is the answer it
//! already had — never a success for a call nothing made.
//!
//! ## The Region an action is called in
//!
//! One parameter belongs to no action's own request shape and may be mapped onto EVERY
//! first-class subtype ([`REGION_PARAMETER`]): the Region the gateway sends the call to. An
//! integration that maps none calls the action in the api's OWN Region, which is the Region
//! the request was addressed in, so the mapping only ever moves a call this emulator would
//! otherwise have made at home.

use std::time::Duration;

use aws_smithy_runtime_api::http::{Response as RtResponse, StatusCode};
use aws_smithy_types::body::SdkBody;
use serde_json::Value;
use smithy_server_runtime::OperationContext;

use super::super::data_plane::UNPLACEABLE_STATUS;
use super::dispatch::Dispatch;
use crate::state::Integration;

/// The provider name the credential of an integration's role is reported under by the SDK's
/// own configuration. It names where the credential came from and carries no secret.
const INTEGRATION_ROLE_PROVIDER: &str = "ApiGatewayIntegrationCredentials";

/// The media types the action's answer is carried to the caller as — one per wire form an
/// api this emulator performs an action over states an answer in: the document an AWS JSON
/// protocol answers with, and the envelope a QUERY interface answers with — and the status a
/// performed action answers with. An action whose answer is a REST interface's own PAYLOAD
/// carries the media type THAT interface stated for it instead, which is a value of the
/// answer rather than a constant here ([`Performed::payload`]).
const JSON_CONTENT_TYPE: &str = "application/json";
const XML_CONTENT_TYPE: &str = "text/xml";
const PERFORMED_STATUS: u16 = 200;

/// The parameter every first-class subtype may map and no action's own request shape declares:
/// the Region API Gateway sends the call to. An integration mapping none has the action called
/// in the api's own Region (see the module docs).
const REGION_PARAMETER: &str = "Region";

/// Build the client ONE in-process hop is made with: the AWS SDK for the service the action
/// belongs to, driven over the emulator's own transport.
///
/// The transport is in-process, so there is nothing to retry, time out or watch for a
/// stalled stream — each of those would need a sleep implementation this client is not given
/// — and the deadline is the integration's own `TimeoutInMillis`, applied by the caller
/// below. The endpoint URL is addressing for that transport and not a host this process
/// connects to, and it is built from the Region alone.
///
/// The credential is the integration's role session when one could be minted, and otherwise
/// the one the callback hands this handler ([`credentials`]). Neither is reported or logged,
/// and the CALLER's own credential never travels to the action.
macro_rules! action_client {
    ($sdk:ident, $callback:expr, $endpoint:expr, $region:expr, $identity:expr) => {{
        let configured = ::$sdk::Config::builder()
            .behavior_version(::$sdk::config::BehaviorVersion::latest())
            .http_client($callback.http_client())
            .region(::$sdk::config::Region::new($region.to_string()))
            .endpoint_url(format!("https://{}.{}.amazonaws.com", $endpoint, $region))
            .retry_config(::$sdk::config::retry::RetryConfig::disabled())
            .timeout_config(::$sdk::config::timeout::TimeoutConfig::disabled())
            .identity_cache(::$sdk::config::IdentityCache::no_cache())
            .stalled_stream_protection(
                ::$sdk::config::StalledStreamProtectionConfig::disabled(),
            );
        let configured = match $identity {
            Some(identity) => configured.credentials_provider(::$sdk::config::Credentials::new(
                identity.access_key_id.clone(),
                identity.secret_access_key.clone(),
                identity.session_token.clone(),
                None,
                $crate::service::invoke::service_action::INTEGRATION_ROLE_PROVIDER,
            )),
            None => configured.credentials_provider($callback.aws_credentials_provider()),
        };
        ::$sdk::Client::from_conf(configured.build())
    }};
}

mod appconfig;
pub mod credentials;
mod eventbridge;
mod kinesis;
pub mod parameters;
mod sqs;
mod stepfunctions;

use credentials::SigningIdentity;
use parameters::Mapped;

/// Why the action produced no answer of its own to report.
#[derive(Debug, Clone)]
pub enum Unperformed {
    /// The call was made and had not answered when the integration's timeout elapsed.
    TimedOut(Duration),
    /// The service serving the action ANSWERED, refusing the call: a permission the
    /// integration's role does not hold, a parameter that service will not take, a resource
    /// it does not hold. The call WAS served, so what it answered is the answer the gateway
    /// has to report, and it is relayed as that service stated it.
    Answered(ServiceAnswer),
    /// The action was not performed at all: a subtype this emulator cannot perform, a
    /// mapping the action cannot be called with, or a call that reached no such service.
    NotPerformed(String),
    /// The REQUEST carried no value for the mapping expression the integration maps onto a
    /// parameter the action REQUIRES, so there was nothing to call the action with. The
    /// mapping is the api's own configuration and the request is what failed to satisfy it,
    /// which is why this is a different class from an integration this gateway cannot
    /// perform at all.
    Unmappable(String),
}

impl Unperformed {
    /// One sentence for the emulator's own log, never for the caller.
    pub fn reason(&self) -> String {
        match self {
            Unperformed::TimedOut(after) => format!(
                "the action had not answered {} ms after it was called",
                after.as_millis()
            ),
            Unperformed::Answered(answered) => answered.reason(),
            Unperformed::NotPerformed(detail) | Unperformed::Unmappable(detail) => detail.clone(),
        }
    }
}

/// The answer the service serving the action stated, as the gateway relays it to the caller.
///
/// A first-class integration is the caller reaching that service THROUGH the api, so the
/// answer the caller gets for a call the service refused is THAT SERVICE'S OWN ANSWER: its
/// status, and the error document it stated, byte for byte, under the media type it stated
/// it in. A client of such a route reads the refusal it would have read calling the action
/// itself — the error shape as that service's own protocol NAMES it, which for a service
/// whose wire carries a fully qualified shape id is that id, and the detail text under the
/// member that service's own error shape declares it in — so the document is relayed rather
/// than re-encoded into a shape of this gateway's own, exactly as a PERFORMED action's
/// answer is ([`Performed`]). Nothing of the document is this gateway's wording, nothing is
/// added to it and nothing is renamed in it.
///
/// The error shape and the detail text that service named are READ off it for the
/// emulator's own log alone ([`reason`](Self::reason)), never to rebuild the body.
#[derive(Debug, Clone)]
pub struct ServiceAnswer {
    /// The status that service answered with.
    status: u16,
    /// One sentence about that answer for the emulator's own log, worded where the answer
    /// was read ([`unperformed`]).
    reason: String,
    /// The document that service answered, as it sent it.
    document: Vec<u8>,
    /// The media type it stated that document under, and `None` for an answer that stated
    /// none — which is then relayed under the media type a JSON error document carries,
    /// since that is the form this gateway states an answer of its own in.
    content_type: Option<String>,
}

impl ServiceAnswer {
    /// One sentence about that answer for the emulator's own log.
    fn reason(&self) -> String {
        self.reason.clone()
    }

    /// That answer, as the response the caller receives: the status and the document that
    /// service stated, unchanged.
    pub fn relayed(&self) -> RtResponse {
        let length = self.document.len();
        let mut response = RtResponse::new(
            StatusCode::try_from(self.status).unwrap_or(
                StatusCode::try_from(UNPLACEABLE_STATUS).expect("500 is a valid status code"),
            ),
            SdkBody::from(self.document.clone()),
        );
        let headers = response.headers_mut();
        let _ = headers.try_insert(
            "content-type",
            self.content_type
                .clone()
                .unwrap_or_else(|| JSON_CONTENT_TYPE.to_string()),
        );
        let _ = headers.try_insert("content-length", length.to_string());
        response
    }
}

/// The answer a performed action produced, as the api it was performed over states one on
/// the wire.
///
/// A first-class integration is the caller reaching that service THROUGH the api, so what the
/// caller receives is the answer the action gave in the form the interface it was performed
/// over states one in — the document an AWS JSON protocol answers with, the
/// `{Action}Response` envelope a QUERY interface answers with, or, where that interface binds
/// the result to the response's own PAYLOAD, those bytes under the media type it stated for
/// them — and not a re-encoding of it into a shape or media type of this gateway's own: a
/// client of such a route parses the answer it would have been given calling that action
/// itself, which is where it reads the id of what it just did or the content it just asked
/// for. Which form an action is relayed in is that action's own module's to state, from what
/// is recorded for its subtype.
#[derive(Debug, Clone)]
pub struct Performed {
    /// The answer's body, exactly as that api states one.
    body: Vec<u8>,
    /// The media type it carries it under, and `None` for an answer the interface stated no
    /// media type for — which is then reported with none rather than with one guessed here.
    content_type: Option<::std::borrow::Cow<'static, str>>,
    /// Every OTHER header that interface binds a member of the answer onto, as it stated it:
    /// a REST interface states part of an answer in headers, and those are as much of the
    /// answer as the payload is.
    headers: Vec<(&'static str, String)>,
}

impl Performed {
    /// The answer of an action performed over an api that states one as a JSON document.
    fn json(document: &Value) -> Self {
        Self {
            body: document.to_string().into_bytes(),
            content_type: Some(::std::borrow::Cow::Borrowed(JSON_CONTENT_TYPE)),
            headers: Vec::new(),
        }
    }

    /// The answer of an action performed over a QUERY interface, which states one as the
    /// XML `{Action}Response` envelope that interface wraps an action's result in.
    fn query_envelope(envelope: String) -> Self {
        Self {
            body: envelope.into_bytes(),
            content_type: Some(::std::borrow::Cow::Borrowed(XML_CONTENT_TYPE)),
            headers: Vec::new(),
        }
    }

    /// The answer of an action performed over a REST interface that binds its result to the
    /// response's own PAYLOAD: the bytes are the body as they stand, `content_type` is the
    /// media type that interface stated describes them (and `None` where it stated none), and
    /// `headers` are the other members it binds onto headers.
    fn payload(
        body: Vec<u8>,
        content_type: Option<String>,
        headers: Vec<(&'static str, String)>,
    ) -> Self {
        Self {
            body,
            content_type: content_type.map(::std::borrow::Cow::Owned),
            headers,
        }
    }

    /// That answer, as the response the caller receives.
    fn response(self) -> RtResponse {
        let length = self.body.len();
        let mut response = RtResponse::new(
            StatusCode::try_from(PERFORMED_STATUS).unwrap_or(
                StatusCode::try_from(UNPLACEABLE_STATUS).expect("500 is a valid status code"),
            ),
            SdkBody::from(self.body),
        );
        let headers = response.headers_mut();
        if let Some(content_type) = self.content_type {
            let _ = headers.try_insert("content-type", content_type.into_owned());
        }
        for (name, value) in self.headers {
            let _ = headers.try_insert(name, value);
        }
        let _ = headers.try_insert("content-length", length.to_string());
        response
    }
}

/// Perform the service action `subtype` names, and answer the caller with what it returned.
pub async fn perform<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &OperationContext<'_>,
    dispatch: &Dispatch,
    integration: &Integration,
    subtype: &str,
    timeout: Duration,
) -> Result<RtResponse, Unperformed> {
    let Some(action) = Action::named(subtype) else {
        return Err(Unperformed::NotPerformed(format!(
            "this emulator performs no integration of the subtype {subtype}"
        )));
    };
    // Reading the request's own parts is CPU-bound and holds no lock: yielding here gives a
    // cancellation or shutdown signal somewhere to land before that work starts, and before
    // the deadline below is armed.
    ::tokio::task::yield_now().await;
    let mapped = parameters::resolve(
        &integration.request_parameters,
        &dispatch.request,
        &dispatch.invocation,
    );
    let carried: Vec<&str> = action
        .parameters()
        .iter()
        .copied()
        .chain(::std::iter::once(REGION_PARAMETER))
        .collect();
    if let Some(beyond) = mapped.beyond(&carried) {
        return Err(Unperformed::NotPerformed(format!(
            "the integration maps the request parameter {beyond}, which this emulator does \
             not carry into {subtype}"
        )));
    }
    if let Some(unresolved) = mapped.unresolved_required(action.required_parameters()) {
        return Err(Unperformed::Unmappable(format!(
            "this request carries no value for the {unresolved} the integration maps onto \
             {subtype}, which that action requires"
        )));
    }
    // The role's session is resolved BEFORE the call and with no store of this service's
    // locked, because minting one takes the token service's and IAM's locks. A role this
    // emulator's IAM holds that API Gateway may NOT assume has no session to be called under
    // and is not called with the ambient credential either: the gateway could not have made
    // this call at all, which is the "produced no response" class and not a refusal the
    // backend stated ([`credentials`]).
    let identity = match credentials::integration_identity(
        engine,
        ctx,
        integration.credentials_arn.as_deref(),
    ) {
        Ok(identity) => identity,
        Err(credentials::Unassumable(reason)) => return Err(Unperformed::NotPerformed(reason)),
    };
    // The Region the action is called in: the one the integration maps, and otherwise the
    // api's own.
    let region = mapped
        .get(REGION_PARAMETER)
        .map_or_else(|| dispatch.request.region.clone(), str::to_string);
    let call = action.invoke(ctx, &region, identity.as_ref(), &mapped);
    let answered = match ::tokio::time::timeout(timeout, call).await {
        Ok(answered) => answered,
        Err(_elapsed) => return Err(Unperformed::TimedOut(timeout)),
    };
    answered.map(Performed::response)
}

/// The service actions this emulator performs for a first-class subtype integration.
#[derive(Debug, Clone, Copy)]
enum Action {
    /// `AppConfig-GetConfiguration`: read the configuration in force for the triple it names.
    AppConfigGetConfiguration,
    /// `EventBridge-PutEvents`: publish the mapped event onto the bus it names.
    EventBridgePutEvents,
    /// `Kinesis-PutRecord`: put the mapped record on the stream it names.
    KinesisPutRecord,
    /// `SQS-SendMessage`: send the mapped message to the queue it names.
    SqsSendMessage,
    /// `SQS-ReceiveMessage`: read the queue it names.
    SqsReceiveMessage,
    /// `SQS-DeleteMessage`: delete the message its handle names off that queue.
    SqsDeleteMessage,
    /// `SQS-PurgeQueue`: empty the queue it names.
    SqsPurgeQueue,
    /// `StepFunctions-StartExecution`: start an execution of the state machine it names.
    StepFunctionsStartExecution,
    /// `StepFunctions-StartSyncExecution`: start one synchronously and answer what it came
    /// to.
    StepFunctionsStartSyncExecution,
    /// `StepFunctions-StopExecution`: stop the execution it names.
    StepFunctionsStopExecution,
}

impl Action {
    /// The action `subtype` names, or `None` for a subtype this emulator cannot perform.
    ///
    /// Matched exactly: an `IntegrationSubtype` is the action's own name, so a value spelled
    /// any other way names no action.
    fn named(subtype: &str) -> Option<Self> {
        match subtype {
            appconfig::GET_CONFIGURATION_SUBTYPE => Some(Self::AppConfigGetConfiguration),
            eventbridge::PUT_EVENTS_SUBTYPE => Some(Self::EventBridgePutEvents),
            kinesis::PUT_RECORD_SUBTYPE => Some(Self::KinesisPutRecord),
            sqs::SEND_MESSAGE_SUBTYPE => Some(Self::SqsSendMessage),
            sqs::RECEIVE_MESSAGE_SUBTYPE => Some(Self::SqsReceiveMessage),
            sqs::DELETE_MESSAGE_SUBTYPE => Some(Self::SqsDeleteMessage),
            sqs::PURGE_QUEUE_SUBTYPE => Some(Self::SqsPurgeQueue),
            stepfunctions::START_EXECUTION_SUBTYPE => Some(Self::StepFunctionsStartExecution),
            stepfunctions::START_SYNC_EXECUTION_SUBTYPE => {
                Some(Self::StepFunctionsStartSyncExecution)
            }
            stepfunctions::STOP_EXECUTION_SUBTYPE => Some(Self::StepFunctionsStopExecution),
            _ => None,
        }
    }

    /// Every parameter of this action an integration may map, which is the set its own
    /// request shape declares.
    fn parameters(self) -> &'static [&'static str] {
        match self {
            Self::AppConfigGetConfiguration => appconfig::GET_CONFIGURATION_PARAMETERS,
            Self::EventBridgePutEvents => eventbridge::PUT_EVENTS_PARAMETERS,
            Self::KinesisPutRecord => kinesis::PUT_RECORD_PARAMETERS,
            Self::SqsSendMessage => sqs::SEND_MESSAGE_PARAMETERS,
            Self::SqsReceiveMessage => sqs::RECEIVE_MESSAGE_PARAMETERS,
            Self::SqsDeleteMessage => sqs::DELETE_MESSAGE_PARAMETERS,
            Self::SqsPurgeQueue => sqs::PURGE_QUEUE_PARAMETERS,
            Self::StepFunctionsStartExecution => stepfunctions::START_EXECUTION_PARAMETERS,
            Self::StepFunctionsStartSyncExecution => {
                stepfunctions::START_SYNC_EXECUTION_PARAMETERS
            }
            Self::StepFunctionsStopExecution => stepfunctions::STOP_EXECUTION_PARAMETERS,
        }
    }

    /// Every parameter of this action a call must carry a value for, which is the set its own
    /// request shape marks REQUIRED.
    fn required_parameters(self) -> &'static [&'static str] {
        match self {
            Self::AppConfigGetConfiguration => appconfig::GET_CONFIGURATION_REQUIRED_PARAMETERS,
            Self::EventBridgePutEvents => eventbridge::PUT_EVENTS_REQUIRED_PARAMETERS,
            Self::KinesisPutRecord => kinesis::PUT_RECORD_REQUIRED_PARAMETERS,
            Self::SqsSendMessage => sqs::SEND_MESSAGE_REQUIRED_PARAMETERS,
            Self::SqsReceiveMessage => sqs::RECEIVE_MESSAGE_REQUIRED_PARAMETERS,
            Self::SqsDeleteMessage => sqs::DELETE_MESSAGE_REQUIRED_PARAMETERS,
            Self::SqsPurgeQueue => sqs::PURGE_QUEUE_REQUIRED_PARAMETERS,
            Self::StepFunctionsStartExecution => {
                stepfunctions::START_EXECUTION_REQUIRED_PARAMETERS
            }
            Self::StepFunctionsStartSyncExecution => {
                stepfunctions::START_SYNC_EXECUTION_REQUIRED_PARAMETERS
            }
            Self::StepFunctionsStopExecution => {
                stepfunctions::STOP_EXECUTION_REQUIRED_PARAMETERS
            }
        }
    }

    /// Call the action, and answer the document the service returned, in the form the
    /// interface it was performed over states one in.
    async fn invoke(
        self,
        ctx: &OperationContext<'_>,
        region: &str,
        identity: Option<&SigningIdentity>,
        mapped: &Mapped,
    ) -> Result<Performed, Unperformed> {
        match self {
            Self::AppConfigGetConfiguration => {
                appconfig::get_configuration(ctx, region, identity, mapped).await
            }
            Self::EventBridgePutEvents => {
                eventbridge::put_events(ctx, region, identity, mapped).await
            }
            Self::KinesisPutRecord => kinesis::put_record(ctx, region, identity, mapped).await,
            Self::SqsSendMessage => sqs::send_message(ctx, region, identity, mapped).await,
            Self::SqsReceiveMessage => sqs::receive_message(ctx, region, identity, mapped).await,
            Self::SqsDeleteMessage => sqs::delete_message(ctx, region, identity, mapped).await,
            Self::SqsPurgeQueue => sqs::purge_queue(ctx, region, identity, mapped).await,
            Self::StepFunctionsStartExecution => {
                stepfunctions::start_execution(ctx, region, identity, mapped).await
            }
            Self::StepFunctionsStartSyncExecution => {
                stepfunctions::start_sync_execution(ctx, region, identity, mapped).await
            }
            Self::StepFunctionsStopExecution => {
                stepfunctions::stop_execution(ctx, region, identity, mapped).await
            }
        }
    }
}

/// Why one call produced no answer of its own, told apart the way every other in-process hop
/// of this service tells it apart: a call that reached no such service in this emulator is
/// reported as that ([`::service_common::in_process_refusal`]) rather than as a backend
/// answer — mapping it as one would report a status for a call nothing served — while a
/// refusal the SERVICE itself stated is that refusal, relayed to the caller
/// ([`ServiceAnswer`]).
fn unperformed<Error>(
    action: &str,
    error: &::aws_smithy_runtime_api::client::result::SdkError<
        Error,
        ::aws_smithy_runtime_api::http::Response,
    >,
) -> Unperformed
where
    Error: ::aws_smithy_types::error::metadata::ProvideErrorMetadata,
{
    use ::aws_smithy_types::error::metadata::ProvideErrorMetadata as _;

    let Some(answered) = error.raw_response() else {
        return Unperformed::NotPerformed(format!(
            "{action} produced no answer: {}",
            error.code().unwrap_or("an unnamed error")
        ));
    };
    let body = answered
        .body()
        .bytes()
        .map(<[u8]>::to_vec)
        .unwrap_or_default();
    if ::service_common::in_process_refusal::is_transport_refusal(&body) {
        return Unperformed::NotPerformed(format!(
            "the {action} call reached no such service in this emulator, so no answer exists \
             to report"
        ));
    }
    Unperformed::Answered(ServiceAnswer {
        status: answered.status().as_u16(),
        // The error SHAPE that service named and the TEXT it stated, read off the answer it
        // sent: `ProvideErrorMetadata` is the one reading of either, and both are for the
        // emulator's own log, since the document the CALLER receives is that answer's own.
        reason: format!(
            "{action} was refused with {} {}: {}",
            answered.status().as_u16(),
            error.code().unwrap_or("an unnamed error"),
            error.message().unwrap_or_default()
        ),
        // The answer itself, as that service stated it: the document it sent and the media
        // type it stated for it, which is what the caller is relayed.
        content_type: answered.headers().get("content-type").map(str::to_string),
        document: body,
    })
}

/// The response header a service whose model carries `awsQueryCompatible` reports the LEGACY
/// QUERY code of the class it refused with in, beside the fault side, as `{code};{fault}`.
///
/// That is the one place such a service's answer carries the code a QUERY client branches on:
/// its body names the error SHAPE instead, because the wire it migrated to has nowhere for
/// the code. So it is what a refusal relayed in the query FORM states as its `Code`.
const QUERY_ERROR_HEADER: &str = "x-amzn-query-error";

/// The separator that header states the two halves of its report under.
const QUERY_ERROR_SEPARATOR: char = ';';

/// Which side a fault is on, as a query interface's `Type` states it: the CALLER's for every
/// refusal it caused, and the SERVICE's for a failure the service caused.
const SENDER_FAULT: &str = "Sender";
const RECEIVER_FAULT: &str = "Receiver";

/// The lowest status whose fault is the serving service's own rather than the caller's.
const FIRST_SERVER_FAULT_STATUS: u16 = 500;

/// The fault a service STATED, as the parts an interface that states a fault document of its
/// own writes one from.
///
/// Every one of them is that service's own: this gateway restates the fault in the form the
/// interface the action was performed over states one in, and words none of it.
#[derive(Debug, Clone, Copy)]
pub struct StatedFault<'a> {
    /// Which side the fault is on ([`SENDER_FAULT`], [`RECEIVER_FAULT`]).
    pub fault: &'a str,
    /// The class that service named, under the code a client of that interface knows it by.
    pub code: &'a str,
    /// The sentence that service stated about the refusal.
    pub message: &'a str,
    /// The request that service named for the call it served, and `None` where it named none.
    pub request: Option<&'a str>,
}

/// Why one call to a QUERY INTERFACE produced no answer of its own: the same reading as
/// [`unperformed`], with a refusal the service STATED restated as the fault document that
/// interface states — `envelope`, which is the performing module's to write, since the
/// envelope is a fact about that api's own wire.
///
/// A call that reached no such service, and one that answered nothing at all, are unchanged:
/// there is no fault to state, so they stay the "integration produced no response" class.
///
/// Nothing in the document is worded here. The class is the LEGACY QUERY code that service
/// reported for it ([`QUERY_ERROR_HEADER`]) — which is the name a query client branches on —
/// falling back to the error shape it named where it reported none; the sentence is the one it
/// stated; the fault side is the one it reported, and otherwise the side its own status puts
/// the fault on; and the request named is the request it named for the call it served.
fn unperformed_in_query_form<Error>(
    action: &str,
    error: &::aws_smithy_runtime_api::client::result::SdkError<
        Error,
        ::aws_smithy_runtime_api::http::Response,
    >,
    envelope: impl FnOnce(StatedFault<'_>) -> String,
) -> Unperformed
where
    Error: ::aws_smithy_types::error::metadata::ProvideErrorMetadata,
{
    use ::aws_smithy_types::error::metadata::ProvideErrorMetadata as _;

    let mut unperformed = unperformed(action, error);
    let Unperformed::Answered(answered) = &mut unperformed else {
        return unperformed;
    };
    let reported = error
        .raw_response()
        .and_then(|response| response.headers().get(QUERY_ERROR_HEADER))
        .map(|report| report.split_once(QUERY_ERROR_SEPARATOR).unwrap_or((report, "")));
    let side = if answered.status >= FIRST_SERVER_FAULT_STATUS {
        RECEIVER_FAULT
    } else {
        SENDER_FAULT
    };
    let request = error
        .raw_response()
        .and_then(::service_common::query_error_envelope::reported_request_id);
    let stated = StatedFault {
        fault: reported
            .map(|(_, fault)| fault)
            .filter(|fault| !fault.is_empty())
            .unwrap_or(side),
        code: reported
            .map(|(code, _)| code)
            .filter(|code| !code.is_empty())
            .or_else(|| error.code())
            .unwrap_or_default(),
        message: error.message().unwrap_or_default(),
        request: request.as_deref(),
    };
    answered.document = envelope(stated).into_bytes();
    answered.content_type = Some(XML_CONTENT_TYPE.to_string());
    unperformed
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a subtype names the action it spells, and nothing else — and every action
    /// names the parameters its own request shape declares.
    #[test]
    fn a_subtype_names_the_action_it_spells() {
        // Rows differ along the SPELLING: each performed subtype, a case-folded spelling of
        // one, a subtype of a service this emulator does not perform the action of, and an
        // empty value.
        let rows: &[(&str, &str, Option<&str>)] = &[
            (
                "the AppConfig read",
                appconfig::GET_CONFIGURATION_SUBTYPE,
                Some("Configuration"),
            ),
            (
                "the EventBridge publication",
                eventbridge::PUT_EVENTS_SUBTYPE,
                Some("Detail"),
            ),
            (
                "the Kinesis put",
                kinesis::PUT_RECORD_SUBTYPE,
                Some("PartitionKey"),
            ),
            ("the SQS send", sqs::SEND_MESSAGE_SUBTYPE, Some("MessageBody")),
            (
                "the SQS receive",
                sqs::RECEIVE_MESSAGE_SUBTYPE,
                Some("VisibilityTimeout"),
            ),
            (
                "the SQS delete",
                sqs::DELETE_MESSAGE_SUBTYPE,
                Some("ReceiptHandle"),
            ),
            ("the SQS purge", sqs::PURGE_QUEUE_SUBTYPE, Some("QueueUrl")),
            (
                "the Step Functions start",
                stepfunctions::START_EXECUTION_SUBTYPE,
                Some("StateMachineArn"),
            ),
            (
                "the synchronous Step Functions start",
                stepfunctions::START_SYNC_EXECUTION_SUBTYPE,
                Some("StateMachineArn"),
            ),
            (
                "the Step Functions stop",
                stepfunctions::STOP_EXECUTION_SUBTYPE,
                Some("ExecutionArn"),
            ),
            ("a case-folded spelling", "eventbridge-putevents", None),
            (
                "an action this emulator does not perform",
                "S3-PutObject",
                None,
            ),
            ("nothing at all", "", None),
        ];
        for (case, subtype, expected) in rows {
            let action = Action::named(subtype);
            let carries = action.map(|action| action.parameters());
            assert_eq!(
                carries.is_some(),
                expected.is_some(),
                "case {case:?}: expected an action={}, got {action:?}",
                expected.is_some()
            );
            if let (Some(parameters), Some(expected)) = (carries, expected) {
                assert!(
                    parameters.contains(expected),
                    "case {case:?}: expected {expected:?} among {parameters:?}"
                );
            }
        }
    }
}
