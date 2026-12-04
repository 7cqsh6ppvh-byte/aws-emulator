// SPDX-License-Identifier: CC0-1.0

//! The ONE call a gateway makes on a target's behalf: signed as a session of the gateway's
//! role, carried over the in-process transport into this same emulator, and reported as
//! whatever the called endpoint answered.
//!
//! Every target shape whose tools are reached by an AWS request — a REST API stage
//! ([`super::rest_api_stage`]) and a built-in connector ([`super::connector`]) — makes that
//! request the same way, so the credential, the signing and the classification of the
//! answer live here once:
//!
//! * the request is made AS THE GATEWAY'S ROLE. The gateway was created with a `roleArn`,
//!   and which resources a call of it may reach is the CALLED service's own authorization
//!   decision, so the request presents a session of that role ([`role_session`]) and the
//!   called endpoint's answer — refusal included — is what the tool reports. The session is
//!   minted by the token service's own mint, lives for the one call and is forgotten on
//!   every path out of it ([`forget_session`]), so no credential outlives the call it was
//!   minted for;
//! * where nothing can be shown about that role — this emulator holds no IAM record of it,
//!   there is no token service to mint a session with, or the mint is refused — the call
//!   carries the credential the framework hands this emulator's handlers, which is what
//!   every other in-process call between two of its services presents. Refusing a call on a
//!   role this emulator knows nothing about would deny calls AWS permits;
//! * the request goes over the in-process transport
//!   ([`::smithy_server_runtime::EmbeddedEmulator::http_connector`]) to this emulator's own
//!   endpoint: no socket is opened and no name is resolved. That is also why there is
//!   nothing to retry — the bound below is what keeps a tool call from hanging on a
//!   transport that never completes.
//!
//! Nothing here constructs an access key id, a secret or a session token, and none of them
//! is ever reported to a caller, written to a file or logged.

use ::std::time::{Duration, SystemTime};

use ::service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts_store;
use ::smithy_server_runtime::OperationContext;

/// The header a temporary credential's session token travels in.
const SESSION_TOKEN_FIELD: &str = "x-amz-security-token";

/// How long ONE call a tool makes is waited for. The transport is in-process, so an
/// endpoint this emulator serves answers within it many times over; the bound is what keeps
/// a tool call from hanging on a transport that never completes.
pub(super) const CALL_TIMEOUT: Duration = Duration::from_secs(5);

/// How long the session one tool call is made with lasts. `sts:AssumeRole` documents 3600
/// seconds as the default duration of a role session ("`DurationSeconds` … Default: 3600
/// seconds"); one call is served well inside it.
const SESSION_SECONDS: i32 = 3600;

/// The range `Role$MaxSessionDuration` may carry: "Minimum value of 3600. Maximum value of
/// 43200" (`UpdateRole`). A stored value outside it is not a maximum AWS could have
/// recorded, so it caps nothing and the default duration stands.
const MAX_SESSION_DURATION_RANGE: ::std::ops::RangeInclusive<i32> = 3600..=43_200;

/// The name of the session a gateway opens of its role to reach a target: what the
/// principal of such a call is named by, which is what a refusal of it blames.
///
/// It is a FIXED name, the one recorded for the session a gateway invokes a target under
/// its own role with, so the session-name component of the principal a called service
/// resolves says that the call came from a gateway's invocation of a target rather than
/// from anything else that role is assumed for — which is what a policy condition and a
/// refusal of such a call are read against.
const ROLE_SESSION_NAME: &str = "gateway-session-invocation";

/// What one call a gateway made on a target's behalf came to.
#[derive(Debug)]
pub(super) enum Answer {
    /// The endpoint ANSWERED, with the status and the body it answered — whether it served
    /// the call or refused it.
    Answered { status: u16, body: Vec<u8> },
    /// NOTHING answered: the request reached no endpoint, was not answered within the time
    /// one call is given, or could not be made at all.
    Unreached(String),
}

/// Make `request` as a session of `role_arn`, signed under `signing_name` for `region`, and
/// report what answered.
pub(super) async fn send<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &OperationContext<'_>,
    signing_name: &str,
    region: &str,
    role_arn: &str,
    request: ::http::Request<Vec<u8>>,
    timeout: Duration,
) -> Answer {
    use ::aws_smithy_runtime_api::client::http::HttpConnector as _;

    let mut request = request;
    // The session of the gateway's role this one call is made with, where one can be
    // minted: the called endpoint resolves the principal it speaks for and its own
    // authorization decides the call.
    let session = role_session(engine, ctx, role_arn);
    if let Some(session) = &session {
        match ::http::HeaderValue::from_str(&session.session_token) {
            Ok(value) => {
                request.headers_mut().insert(SESSION_TOKEN_FIELD, value);
            }
            Err(error) => {
                forget_session(engine, ctx, session);
                return Answer::Unreached(format!(
                    "the call does not render a request ({error})"
                ));
            }
        }
    }
    let signed = match &session {
        Some(session) => {
            ::service_common::in_process_sigv4::sign_in_process_request_as(
                &mut request,
                signing_name,
                region,
                &session.access_key_id,
                &session.secret_access_key,
            )
            .await
        }
        None => {
            ::service_common::in_process_sigv4::sign_callback_request(
                &mut request,
                signing_name,
                region,
                ctx.callback(),
            )
            .await
        }
    };
    let answer = match signed {
        Err(error) => Answer::Unreached(format!("the call could not be signed ({error})")),
        Ok(()) => {
            let (parts, payload) = request.into_parts();
            let request = ::http::Request::from_parts(
                parts,
                ::aws_smithy_types::body::SdkBody::from(::bytes::Bytes::from(payload)),
            );
            match ::aws_smithy_runtime_api::http::Request::try_from(request) {
                Err(error) => {
                    Answer::Unreached(format!("the address is not a request ({error})"))
                }
                Ok(request) => {
                    let dialled = ::tokio::time::timeout(
                        timeout,
                        ctx.callback().http_connector().call(request),
                    );
                    answered(dialled.await, timeout)
                }
            }
        }
    };
    // The session was minted for THIS call: it is forgotten on every path out of it, so a
    // credential nothing presents any more is valid nowhere.
    if let Some(session) = &session {
        forget_session(engine, ctx, session);
    }
    answer
}

/// What the transport came back with, classified.
fn answered(
    dialled: Result<
        Result<
            ::aws_smithy_runtime_api::http::Response,
            ::aws_smithy_runtime_api::client::result::ConnectorError,
        >,
        ::tokio::time::error::Elapsed,
    >,
    timeout: Duration,
) -> Answer {
    let Ok(dialled) = dialled else {
        return Answer::Unreached(format!(
            "the target did not answer within {} seconds",
            timeout.as_secs()
        ));
    };
    let answer = match dialled {
        Ok(answer) => answer,
        Err(error) => {
            return Answer::Unreached(format!(
                "the target could not be reached ({})",
                ::aws_smithy_types::error::display::DisplayErrorContext(&error)
            ))
        }
    };
    let status = answer.status().as_u16();
    let body = answer
        .into_body()
        .bytes()
        .map(<[u8]>::to_vec)
        .unwrap_or_default();
    // A refusal the TRANSPORT itself made is not an answer from the target: this emulator
    // serves nothing at that address.
    if ::service_common::in_process_refusal::is_transport_refusal(&body) {
        return Answer::Unreached(
            "no endpoint answered: this emulator serves nothing at that address".to_string(),
        );
    }
    Answer::Answered { status, body }
}

/// The credential ONE call of a target is made with: a session of the gateway's role.
///
/// `None` where nothing can be shown about that role, which leaves the call signed with the
/// credential the framework hands this emulator's handlers (see the module docs).
fn role_session<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &OperationContext<'_>,
    role_arn: &str,
) -> Option<RoleSession> {
    let parsed = ::service_common::arn::parse(role_arn)?;
    let account = parsed.account.to_string();
    let (role_arn, role_id, max_session_duration) = {
        let iam = ::service_com_amazonaws_iam_awsidentitymanagementv20100508::state::service_state(
            engine,
        )?;
        let held = iam.lock();
        let role = held.roles.values().find(|role| role.arn == role_arn)?;
        (
            role.arn.clone(),
            role.role_id.clone(),
            role.max_session_duration
                .filter(|duration| MAX_SESSION_DURATION_RANGE.contains(duration))
                .unwrap_or(SESSION_SECONDS),
        )
    };
    let registry = sts_store::service_state(engine)?;
    let identity = sts_store::Identity {
        user_id: format!("{role_id}:{ROLE_SESSION_NAME}"),
        account,
        // The session ARN the called service resolves and a refusal of the call names,
        // shaped by the tree's one reading of an assumed-role session's principal.
        arn: ::service_common::iam_role::assumed_role_session_arn(&role_arn, ROLE_SESSION_NAME),
    };
    let request = sts_store::NewSession {
        role_arn: Some(role_arn),
        role_id: Some(role_id),
        ..sts_store::NewSession::new(
            identity,
            sts_store::SessionKind::AssumedRole,
            SESSION_SECONDS.min(max_session_duration),
        )
    };
    let minted = sts_store::mint_role_session(
        engine,
        ctx.credential_store(),
        &registry,
        SystemTime::now(),
        request,
    )
    .ok()?;
    Some(RoleSession {
        access_key_id: minted.credentials.access_key_id,
        secret_access_key: minted.credentials.secret_access_key,
        session_token: minted.credentials.session_token,
    })
}

/// Forget the session one call was minted, in both stores that held it: the credential store
/// (so a request presenting it no longer verifies) and the token service's own registry (so
/// it names no identity either).
fn forget_session<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &OperationContext<'_>,
    session: &RoleSession,
) {
    sts_store::forget_audited_session(engine, &session.access_key_id);
    match sts_store::service_state(engine) {
        Some(registry) => registry
            .lock()
            .discard(&session.access_key_id, ctx.credential_store()),
        None => {
            let _ = ctx.credential_store().delete(&session.access_key_id);
        }
    }
}

/// The credential one signed call presents, and the session it speaks for.
///
/// Its `Debug` form carries no secret: the id names the credential, which is what an answer
/// to the call is read back by.
#[derive(Clone)]
struct RoleSession {
    access_key_id: String,
    secret_access_key: String,
    session_token: String,
}

impl ::std::fmt::Debug for RoleSession {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("RoleSession")
            .field("access_key_id", &self.access_key_id)
            .finish_non_exhaustive()
    }
}
