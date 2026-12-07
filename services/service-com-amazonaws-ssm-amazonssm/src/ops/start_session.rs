// SPDX-License-Identifier: CC0-1.0

//! @op StartSession
//! Open a Session Manager session to a managed node and hand the caller what its client
//! connects with: the session's id, the URL back to the agent on the node, and the token
//! that authenticates that connection. This is the ONLY file to touch for this operation.
//!
//! The session is recorded in [`crate::state::sessions`]
//! (`ComAmazonawsSsmAmazonssmState::sessions`), which is what `DescribeSessions` then
//! reports under `Active` and, once `TerminateSession` has ended it, under `History`. One
//! write the start makes before it reads anything is materialising the node registrations
//! the clock already owed
//! ([`crate::state::node_registration::settle_registrations`]): whether the target is
//! managed is a fact about the instant the call arrived, not about who called last.
//!
//! ## Which requests are refused, and with which modelled error
//!
//! * A `Target` whose FORM is not one Session Manager connects to is no question about
//!   connectivity at all: the expression the service publishes for this operation's own
//!   parameter is a constraint on the INPUT, so it is refused as this service's boundary
//!   `ValidationException` ahead of this handler
//!   (`crate::service::refusal`'s stated constraint sets), which is what keeps "fix your
//!   input" and "the node is not reachable" two different answers.
//! * A `Target` that is not a managed node of THIS endpoint, or one whose agent is not
//!   responding (`InstanceInformation$PingStatus`), is `TargetNotConnected`: "The specified
//!   target managed node for the session isn't fully configured for use with Session
//!   Manager … This error is also returned if you attempt to start a session on a managed
//!   node that is located in a different account or Region", which a node held per Region
//!   is. An instance whose instance-profile role does not let the agent register is
//!   therefore refused here, because no registration of it exists
//!   ([`crate::state::node_registration`]).
//! * A `DocumentName` this endpoint resolves no document for is `InvalidDocument` ("The
//!   specified SSM document doesn't exist"), resolved the way every document read of this
//!   service resolves one, so either spelling of a document (its name or its ARN) names it.
//!   So is a name that resolves to a document of another TYPE: what a start runs is "the SSM
//!   document you want to use to define the type of session", whose parameters are "the
//!   parameters defined in the Session document", so a document that is not of the session
//!   type is no session document of that name.
//!   A request that names NO document launches "a shell to the managed node … by default",
//!   which is no document of the account: there is nothing to resolve, the session
//!   reports no `DocumentName`, and there is no declaration for its `Parameters` to be read
//!   against.
//! * `Parameters` that are not the values the session document that WAS resolved declares is
//!   `InvalidParameters`: "You must specify values for all required parameters in the …
//!   document … You can only supply values to parameters defined in the SSM document", and
//!   "the values you want to specify for the parameters defined in the Session document" are
//!   values of that document's own parameters. A KEY the document declares no parameter of is
//!   stated in that refusal's own recorded sentence; every other way the values are not the
//!   document's is stated in the sentence the error class carries
//!   ([`crate::state::sessions::parameter_refusal_message`]). The shape is one this SERVICE
//!   models that this operation's own error list omits, so it is widened onto the error enum
//!   through `extra_errors` rather than answered as another refusal.
//!
//! ## What the caller is handed
//!
//! `StreamUrl` is "a URL back to SSM Agent on the managed node that the Session Manager
//! client uses to send commands and receive output from the node", on the data-channel path
//! the model documents — addressed at the SOCKET this emulator serves that channel on
//! ([`crate::state::session_data_channel`], which the front door cannot serve because it
//! serves one buffered request per call and refuses a protocol upgrade), the only address a
//! client on this machine can reach. `TokenValue` is "an encrypted token value containing
//! session and caller information": a secret, so it is drawn from the emulator's own
//! credential store and never constructed here, the entry minted for it is removed again
//! because it is not a credential of this emulator, and what the session keeps of it is the
//! digest its own channel then recognises it by
//! ([`crate::state::sessions::SessionRecord::token_value`]).
//!
//! ## Shape of an operation
//!
//! Each operation is a struct that owns the shared engine and implements
//! [`smithy_server_runtime::Operation`]. The framework constructs one per service via
//! `StartSession::new(engine)` and drives it through the centralized request walk:
//! deserialize → validate → `handle` → serialize. You write ONLY the `handle` body.
//!
//! ## Reaching this service's state
//!
//! The engine is held on `self` (constructor-injected), NOT passed per request — so
//! engine access is guaranteed by the time any request runs. Reach the store through
//! [`crate::state::service_state`] and read and write it through the guard it hands back:
//!
//! ```ignore
//!     let state = crate::state::service_state(&*self.engine)
//!         .ok_or(/* a modelled server error */)?;
//!     state.lock().your_field = /* ... */;
//! ```
//!
//! `ctx` ([`smithy_server_runtime::OperationContext`]) carries request metadata only —
//! headers, URI, method, and anything middleware placed in `ctx.parts().extensions`.
//! The engine is NOT reached through `ctx`.
//!
//! @generated by the emulator core scaffold op-stub generator.
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ---
//!
//! # Modeled contract for `StartSession`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-ssm-amazonssm/smithy-model/com-amazonaws-ssm-amazonssm.json")
//! ```
//!
//! Initiates a connection to a target (for example, a managed node) for a Session Manager
//! session. Returns a URL and token that can be used to open a WebSocket connection for
//! sending input and receiving outputs. Amazon Web Services CLI usage: start-session is an
//! interactive command that requires the Session Manager plugin to be installed on the
//! client machine making the call. For information, see Install the Session Manager plugin
//! for the Amazon Web Services CLI in the Amazon Web Services Systems Manager User Guide.
//! Amazon Web Services Tools for PowerShell usage: Start-SSMSession isn't currently
//! supported by Amazon Web Services Tools for PowerShell on Windows local machines.
//!
//! ## Input
//!
//! * `DocumentName` (DocumentARN, pattern ^[a-zA-Z0-9_\-.:/]{3,128}$) — The name of the SSM
//!   document you want to use to define the type of session, input parameters, or preferences
//!   for the session. For example, SSM-SessionManagerRunShell. You can call the GetDocument
//!   API to verify the document exists before attempting to start a session. If no document
//!   name is provided, a shell to the managed node is launched by default. For more
//!   information, see Start a session in the Amazon Web Services Systems Manager User Guide.
//! * `Parameters` (SessionManagerParameters) — The values you want to specify for the
//!   parameters defined in the Session document. For more information about these parameters,
//!   see Create a Session Manager preferences document in the Amazon Web Services Systems
//!   Manager User Guide.
//! * `Reason` (SessionReason, len 1..256, pattern ^.{1,256}$) — The reason for connecting to
//!   the instance. This value is included in the details for the Amazon CloudWatch Events
//!   event created when you start the session.
//! * `Target` (SessionTarget, len 1..400) **required** — The managed node to connect to for
//!   the session.
//!
//! ## Output
//!
//! * `SessionId` (SessionId, len 1..96) — The ID of the session.
//! * `StreamUrl` (StreamUrl) — A URL back to SSM Agent on the managed node that the Session
//!   Manager client uses to send commands and receive output from the node. Format:
//!   wss://ssmmessages.region.amazonaws.com/v1/data-channel/session-id?stream=(input|output)
//!   region represents the Region identifier for an Amazon Web Services Region supported by
//!   Amazon Web Services Systems Manager, such as us-east-2 for the US East (Ohio) Region.
//!   For a list of supported region values, see the Region column in Systems Manager service
//!   endpoints in the Amazon Web Services General Reference. session-id represents the ID of
//!   a Session Manager session, such as 1a2b3c4dEXAMPLE.
//! * `TokenValue` (TokenValue, len 0..300) — An encrypted token value containing session and
//!   caller information. This token is used to authenticate the connection to the managed
//!   node, and is valid only long enough to ensure the connection is successful. Never share
//!   your session's token.
//!
//! ## Errors
//!
//! * `InternalServerError` (HTTP 500) — An error occurred on the server side.
//! * `InvalidDocument` (HTTP 400) — The specified SSM document doesn't exist.
//! * `TargetNotConnected` (HTTP 400) — The specified target managed node for the session
//!   isn't fully configured for use with Session Manager. For more information, see Setting
//!   up Session Manager in the Amazon Web Services Systems Manager User Guide. This error is
//!   also returned if you attempt to start a session on a managed node that is located in a
//!   different account or Region
//! * `InvalidParameters` (HTTP 400) — widened in through `extra_errors` (see below): You
//!   must specify values for all required parameters in the Amazon Web Services Systems
//!   Manager document (SSM document). You can only supply values to parameters defined in
//!   the SSM document.

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `StartSessionError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-ssm-amazonssm.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `StartSessionError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
//
// `InvalidParameters` is widened in with `extra_errors`: it is a shape the SERVICE models
// ("You must specify values for all required parameters in the Amazon Web Services Systems
// Manager document (SSM document). You can only supply values to parameters defined in the
// SSM document", `httpError` 400) that this operation's own `errors` list omits, and it is
// what the service answers for a `Parameters` entry the session document does not declare.
// A narrow error list is not a licence to substitute a different shape: the condition is a
// value supplied for a parameter nothing defined, so the answer is that refusal.
#[smithy_macros::operation_error(
    "com.amazonaws.ssm#StartSession",
    extra_errors = ["InvalidParameters"]
)]
#[derive(Debug)]
pub enum StartSessionErrorModeled {
    InternalServerError(InternalServerError),
    InvalidDocument(InvalidDocument),
    InvalidParameters(InvalidParameters),
    TargetNotConnected(TargetNotConnected),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::start_session::StartSessionError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type StartSessionError = crate::scaffolded::Scaffolded<StartSessionErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<StartSessionErrorModeled> for StartSessionError {
    fn from(modeled: StartSessionErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `StartSession` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct StartSession<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> StartSession<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for StartSession<Eng>
{
    type Input = StartSessionInput;
    type Output = StartSessionOutput;
    type Error = StartSessionError;

    const NAME: &'static str = "StartSession";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::START_SESSION_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::START_SESSION_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        use crate::state::sessions;

        // `Target`'s presence and length, `DocumentName`'s pattern and `Reason`'s length
        // are MODELLED constraints, so the centralized walk has already refused anything
        // outside them — and so is the expression this service publishes for `Target`, which
        // the walk's wrapper states beside them (`crate::service::refusal`). What is left to
        // this handler about the REQUEST is the one constrained leaf that walk does not reach,
        // a `Parameters` KEY: it is read here, before anything about the STATE the request
        // asks about, so a request whose shape cannot be served is refused for its shape
        // rather than for what the target happens to be doing.
        if let Some(parameters) = input.parameters.as_ref() {
            if let Some(message) =
                sessions::session_parameter_key_refusal(PARAMETERS_MEMBER, parameters)
            {
                return Err(crate::scaffolded::Scaffolded::validation(message));
            }
        }
        // The values the start supplies for the session document's own parameters, in the
        // order every reading of a document's parameters takes them in.
        let supplied: ::std::collections::BTreeMap<String, Vec<String>> = input
            .parameters
            .clone()
            .unwrap_or_default()
            .into_iter()
            .collect();

        // What is left after that is the STATE the request asks about: whether the target is a
        // node this endpoint can reach, and whether the document it names exists.
        let Some(state) = crate::state::service_state(&*self.engine) else {
            return Err(StartSessionErrorModeled::InternalServerError(
                InternalServerError {
                    message: Some(
                        "this service is mounted on an engine that holds no state".to_string(),
                    ),
                },
            )
            .into());
        };

        let region = crate::state::request_region(ctx.parts());
        let now = ::std::time::SystemTime::now();
        // The registration an instance of this Region had already made by now was owed at
        // the same instant whether or not anybody called, so it is materialised before the
        // store is asked about the target — with no guard of it held.
        crate::state::node_registration::settle_registrations(&*self.engine, &region);
        // "The ID of the Amazon Web Services user that started the session"
        // (`Session$Owner`), read with no guard held because it reads IAM's and STS's
        // stores.
        let owner = crate::state::identity_authorization::caller_arn(&*self.engine, ctx);

        // The guard is taken inside a BLOCK of its own: what follows it awaits the core
        // binding this session's data channel, and a guard that is merely dropped before an
        // await is still part of the future's own storage.
        let session_id = {
            let mut store = state.lock();
            // "Initiates a connection to a target (for example, a managed node)": a session is
            // a connection to a node Systems Manager MANAGES, so the target has to be a node
            // this endpoint holds and the agent on it has to be reachable — which is what
            // `PingStatus` reports. A target no such node answers for is what
            // `TargetNotConnected` exists for, including "a managed node that is located in a
            // different account or Region", since a node is held per Region.
            if !store.node_agent_is_responding(&region, &input.target) {
                return Err(StartSessionErrorModeled::TargetNotConnected(
                    TargetNotConnected {
                        message: Some(format!("{} is not connected.", input.target)),
                    },
                )
                .into());
            }

            // "The name of the SSM document you want to use to define the type of session …
            // You can call the GetDocument API to verify the document exists before attempting
            // to start a session": a name this endpoint resolves no document for is what
            // `InvalidDocument` reports. A request that names none launches "a shell to the
            // managed node … by default", which is no document of this account, so there is
            // nothing to resolve, nothing to refuse, and no declaration for the parameters to
            // be read against.
            let document_name = match crate::state::non_empty(input.document_name.as_deref()) {
                Some(named) => {
                    let Some(document) =
                        store.resolve_document_for_request(named, &region, now)
                    else {
                        return Err(StartSessionErrorModeled::InvalidDocument(InvalidDocument {
                            message: Some(crate::state::document_not_found_message(named)),
                        })
                        .into());
                    };
                    // What a start runs is a SESSION document: the name is "the SSM document
                    // you want to use to define the type of session", whose parameters are "the
                    // parameters defined in the Session document". A document is of one type,
                    // so a name that resolves to a document of any other type names no session
                    // document — the same reading every operation of this service applies to a
                    // document of the wrong type, and the miss `InvalidDocument` reports.
                    if !sessions::is_session_document_type(&document.document_type) {
                        return Err(StartSessionErrorModeled::InvalidDocument(InvalidDocument {
                            message: Some(sessions::not_a_session_document_message(named)),
                        })
                        .into());
                    }
                    // "The values you want to specify for the parameters defined in the Session
                    // document" (`Parameters`): the values a start supplies are values of THAT
                    // document's own parameters — "you must specify values for all required
                    // parameters … You can only supply values to parameters defined in the SSM
                    // document" (`InvalidParameters`). Read with the reading every
                    // document-running operation of this service applies
                    // (`crate::state::commands::parameter_mismatch`), against the DEFAULT
                    // version: a start carries no `DocumentVersion`, so that is the version
                    // this session runs, and a document in the store always holds one.
                    let Some(version) = document.select(crate::state::DOCUMENT_VERSION_DEFAULT)
                    else {
                        return Err(StartSessionErrorModeled::InternalServerError(
                            InternalServerError {
                                message: Some(
                                    "the session document holds no version".to_string(),
                                ),
                            },
                        )
                        .into());
                    };
                    if let Some(mismatch) =
                        crate::state::commands::parameter_mismatch(&version.parsed, &supplied)
                    {
                        return Err(StartSessionErrorModeled::InvalidParameters(
                            InvalidParameters {
                                message: Some(sessions::parameter_refusal_message(&mismatch)),
                            },
                        )
                        .into());
                    }
                    // `Session$DocumentName` is the document's own name, so a request that
                    // named it by ARN reports the name that ARN resolved to.
                    Some(document.name)
                }
                None => None,
            };

            // What keeps this process finite: nothing in the model bounds how many sessions an
            // account starts, and a session that has ended stays in the store because
            // `DescribeSessions` reports it under `History`. A store with no room left is a
            // condition of this side rather than a defect in the request, which is what the
            // modelled server error says.
            if !store.can_hold_another_session() {
                return Err(StartSessionErrorModeled::InternalServerError(
                    InternalServerError {
                        message: Some(format!(
                            "This emulator holds at most {} sessions across every Region",
                            sessions::MAX_SESSIONS_TOTAL
                        )),
                    },
                )
                .into());
            }

            let session_id = sessions::mint_session_id(&owner);
            store.insert_session(
                &region,
                sessions::SessionRecord::started(
                    session_id.clone(),
                    input.target,
                    owner,
                    document_name,
                    crate::state::non_empty(input.reason.as_deref()).map(str::to_string),
                    now,
                ),
            );
            session_id
        };

        // The SOCKET the session's stream is carried on, opened on the first session of this
        // store and kept for its life ([`crate::state::session_data_channel`]) — with no store
        // guard held, because binding is the core's own asynchronous work. A start that could
        // not open one reports no `StreamUrl`, because there would be nothing at it: the
        // session is not recorded for a client that cannot reach its stream.
        let channel = crate::state::session_data_channel::ensure_session_data_channel(
            &self.engine,
            ctx.callback().clone(),
        )
        .await;
        let Some(authority) = channel else {
            state
                .lock()
                .sessions
                .remove(&(region.clone(), session_id.clone()));
            return Err(StartSessionErrorModeled::InternalServerError(
                InternalServerError {
                    message: Some(
                        "this endpoint could not open the session's data channel".to_string(),
                    ),
                },
            )
            .into());
        };

        // The token the caller authenticates the connection with, drawn from the one place
        // every session token of this service is drawn from, with no store guard held.
        let Some(token_value) = sessions::mint_token_value(ctx) else {
            return Err(StartSessionErrorModeled::InternalServerError(
                InternalServerError {
                    message: Some(
                        "the token minted for this session carries no secret".to_string(),
                    ),
                },
            )
            .into());
        };
        // What the session's own data channel then admits a connection on: the DIGEST of that
        // token, which is all a session needs to recognise the one presented on its channel.
        state
            .lock()
            .record_session_token(&region, &session_id, &token_value);

        Ok(StartSessionOutput {
            stream_url: Some(sessions::stream_url(&authority, &session_id)),
            session_id: Some(session_id),
            token_value: Some(token_value),
        })
    }
}

/// The member path a clause about the session parameters names: `StartSessionRequest$Parameters`
/// as the validating walk spells a top-level member.
const PARAMETERS_MEMBER: &str = "parameters";
