// SPDX-License-Identifier: CC0-1.0

//! The CUSTOM authentication flow: the sign-in whose challenges a pool's own Lambda
//! functions decide, serve and judge.
//!
//! `AuthFlowType`: "`CUSTOM_AUTH` — Custom authentication with Lambda triggers"
//! (`AdminInitiateAuth.AuthFlow` and `InitiateAuth.AuthFlow` in this service's model), and
//! the triggers are the three "in the sequence of the custom authentication challenge
//! triggers" (`LambdaConfigType$DefineAuthChallenge`, `$CreateAuthChallenge` and
//! `$VerifyAuthChallengeResponse`). This module is the ORDER those three run in and what
//! each answer moves:
//!
//! 1. the sign-in asks the define function what it owes, over the legs it has taken so far
//!    — none, on the call that starts it;
//! 2. a define answer naming a challenge has the create function SERVE that challenge: its
//!    public parameters are what the caller is answered with
//!    ("the parameters of the challenge are determined by your Lambda function and issued
//!    in the `ChallengeParameters` of a challenge response", `ChallengeName` in this
//!    service's model), and its private parameters are what the answer will be judged
//!    against, kept against the session and never reported;
//! 3. the response to that challenge has the verify function judge the answer it carried,
//!    and that judgement becomes one more leg of the sign-in's session, which the define
//!    function is then asked over again.
//!
//! So the SERVICE decides nothing about a custom challenge: a define answer that fails the
//! authentication refuses the sign-in on the credential it presented
//! ([`super::INCORRECT_CREDENTIALS_MESSAGE`]), one that issues tokens completes it, and one
//! that names a challenge leaves that challenge outstanding on the session — however many
//! times over. A pool that configures none of the three functions for a stage the flow
//! reaches cannot serve this flow at all, which is a configuration refusal rather than a
//! sign-in ([`CUSTOM_AUTH_TRIGGER_NOT_CONFIGURED_MESSAGE`]).
//!
//! One concern of [`super`]'s store, in its own file: both sign-in operations and both
//! challenge-response operations drive the sequence through the two entry points here
//! ([`start_custom_auth`] and [`answer_custom_challenge`]), so no two of them can run a
//! different custom flow.

use super::*;

/// The `AuthFlowType` member this flow serves.
pub const CUSTOM_AUTH_FLOW: &str = "CUSTOM_AUTH";

/// The `ExplicitAuthFlows` values that enable [`CUSTOM_AUTH_FLOW`]: "`ALLOW_CUSTOM_AUTH`:
/// Enable Lambda trigger based authentication", beside the legacy
/// `CUSTOM_AUTH_FLOW_ONLY` the same member documents
/// (`CreateUserPoolClient.ExplicitAuthFlows` in this service's model).
/// `ALLOW_CUSTOM_AUTH` is also one of the three a client that sets no `ExplicitAuthFlows`
/// gets ([`super::DEFAULT_EXPLICIT_AUTH_FLOWS`]).
pub const CUSTOM_AUTH_FLOWS: [&str; 2] = ["ALLOW_CUSTOM_AUTH", "CUSTOM_AUTH_FLOW_ONLY"];

/// The `ChallengeNameType` member a custom challenge is served under: "`CUSTOM_CHALLENGE`:
/// this is returned if your custom authentication flow determines that the user should
/// pass another challenge before tokens are issued" (`ChallengeName` in this service's
/// model).
pub const CUSTOM_CHALLENGE: &str = "CUSTOM_CHALLENGE";

/// The most legs ONE custom sign-in may take.
///
/// The legs of a sign-in are a store a caller GROWS — one entry per response it sends — so
/// a sign-in cannot be challenged without limit: one that has taken this many legs is over
/// and its session carries no further response. The number is this emulator's bound on that
/// store rather than a limit Amazon Cognito documents, and it is far past any sequence a
/// pool's own functions run inside one session's validity window.
const MAX_CUSTOM_AUTH_LEGS: usize = 25;

/// One leg a custom sign-in has already taken, as the define function reads it back in the
/// `session` of its event: which challenge the leg was, what the verify function judged
/// the answer to be, and the metadata the create function recorded for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChallengeResult {
    pub challenge_name: String,
    pub challenge_result: bool,
    pub challenge_metadata: Option<String>,
}

/// A custom-auth sign-in in flight, held against the `Session` token that carries its
/// outstanding challenge.
#[derive(Debug, Clone, Default)]
pub struct CustomAuthExchange {
    /// Every leg this sign-in has taken, oldest first: what the define function decides
    /// the next one over.
    pub history: Vec<ChallengeResult>,
    /// What the create function kept for the OUTSTANDING challenge, which the verify
    /// function is handed back with the answer. Never reported to a caller: it is what
    /// answering the challenge is judged against.
    pub private_challenge_parameters: HashMap<String, String>,
    /// The metadata the create function recorded for the outstanding challenge, which
    /// becomes that leg's own metadata once it is answered.
    pub challenge_metadata: Option<String>,
}

/// Where the custom sequence left the sign-in after one step of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CustomAuthStage {
    /// The define function issued the tokens, so the sign-in is COMPLETE and the stored
    /// user it completed for is what the tokens are minted for.
    Completed { username: String },
    /// A challenge is outstanding: the one the define function named, carrying the
    /// parameters the create function served and the session the response to it presents.
    Challenge {
        challenge_name: String,
        challenge_parameters: HashMap<String, String>,
        session: Option<String>,
    },
}

/// Why a step of the custom sequence did not leave the sign-in at a stage. The operation
/// that drove it maps each one to a modelled error IT declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CustomAuthRefusal {
    /// The define function ENDED the sign-in on a failure, which is a refusal of the
    /// credential the caller presented rather than of anything the request asked for.
    FailedAuthentication,
    /// A trigger of the sequence the flow reached is one this pool configures no function
    /// for, so nothing can decide, serve or judge that stage: the pool's configuration
    /// cannot serve this flow. Carries the trigger that is missing.
    TriggerNotConfigured(&'static str),
    /// One of the three functions failed, as that invocation reported it.
    Trigger(lambda_triggers::Failure),
    /// The sequence completed a sign-in of a name this pool holds no user under, so there
    /// is no account the tokens could be minted for.
    AbsentUser,
    /// The stored state the step reads is gone: the pool, the app client or the exchange
    /// the session carries.
    Unresolved,
    /// The sign-in has taken every leg one may take ([`MAX_CUSTOM_AUTH_LEGS`]), so it is
    /// over: a bound of THIS emulator on a store a caller grows, told apart from the
    /// pool's own refusal of the sign-in even though a caller is answered the same way —
    /// the sign-in did not happen and nothing about it is disclosed.
    LegsExhausted,
}

/// The message a sign-in is refused with when the pool configures no function for a
/// trigger of the custom sequence the flow reached.
///
/// ONE fixed sentence for the whole family: it names neither the trigger that is
/// missing nor the pool, so a caller learns that the flow is not configured for
/// this user pool and nothing more. Amazon Cognito reports it as the parameter
/// refusal of the `AuthFlow` that asked for the sequence — the flow cannot be
/// served at all — rather than as a report about the pool's configuration.
pub const CUSTOM_AUTH_TRIGGER_NOT_CONFIGURED_MESSAGE: &str =
    "Custom auth lambda trigger is not configured for the user pool.";

impl UserPoolClient {
    /// Whether `AuthFlow=CUSTOM_AUTH` is enabled for this client.
    pub fn allows_custom_auth(&self) -> bool {
        self.allows_any_of(&CUSTOM_AUTH_FLOWS)
    }
}

impl ComAmazonawsCognitoidentityproviderAwscognitoidentityproviderserviceState {
    /// Bind `exchange` to the session token `session`, which carries the custom challenge
    /// it is outstanding on.
    ///
    /// The exchanges of sessions this service no longer holds are dropped first: a
    /// challenge is answerable exactly while its session lasts, so an exchange outlives
    /// nothing and this map is held inside the bound on the stored sessions themselves —
    /// at most one entry per stored session, so at most the sessions' own ceiling that
    /// [`Self::start_session`] evicts them down to, and a repeated sign-in cannot grow
    /// this map past the sessions it belongs to.
    pub fn start_custom_auth_exchange(&mut self, session: &str, exchange: CustomAuthExchange) {
        let sessions = &self.auth_sessions;
        self.custom_auth_exchanges
            .retain(|token, _| sessions.contains_key(token));
        self.custom_auth_exchanges
            .insert(session.to_string(), exchange);
    }

    /// The custom-auth exchange bound to the session token `session`, or `None` when this
    /// service holds none for it.
    #[must_use]
    pub fn custom_auth_exchange(&self, session: &str) -> Option<&CustomAuthExchange> {
        self.custom_auth_exchanges.get(session)
    }

    /// Drop the custom-auth exchange bound to `session`: the sign-in it belonged to is
    /// over, completed or refused, so nothing judges an answer against it any more.
    pub fn end_custom_auth_exchange(&mut self, session: &str) {
        self.custom_auth_exchanges.remove(session);
    }
}

/// The `ChallengeParameters` a custom challenge is served with: the ones the create
/// function served, with the user the challenge is for beside them.
///
/// "All of the following challenges require `USERNAME` … in the parameters"
/// (`ChallengeName` in this service's model), which is what the response to this challenge
/// carries back, so the challenge reports the name to carry — under the same entry every
/// other challenge of this service reports it ([`super::CHALLENGE_USERNAME`]). A function
/// that served an entry of that name keeps it: the parameters of a custom challenge are
/// the function's.
#[must_use]
fn custom_challenge_parameters(
    username: &str,
    served: HashMap<String, String>,
) -> HashMap<String, String> {
    let mut parameters = HashMap::new();
    parameters.insert(CHALLENGE_USERNAME.to_string(), username.to_string());
    parameters.extend(served);
    parameters
}

/// START the custom sign-in of `username` in `user_pool_id`, for the app client
/// `client_id`, and report where the sequence left it.
///
/// The define function is asked first, over a sign-in that has taken no leg yet, and what
/// it answers is the whole of what this call does: refuse the credential, complete the
/// sign-in, or leave the challenge it named outstanding on a session this call hands out.
///
/// Every invocation is made with the state lock RELEASED, the way every trigger of this
/// service is invoked, so no other request of this service waits on a function.
#[allow(clippy::too_many_arguments)]
pub async fn start_custom_auth(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    store: &::engine::ServiceState<
        ComAmazonawsCognitoidentityproviderAwscognitoidentityproviderserviceState,
    >,
    user_pool_id: &str,
    client_id: &str,
    username: &str,
    caller: lambda_triggers::Caller<'_>,
    client_metadata: Option<&HashMap<String, String>>,
    now: SystemTime,
) -> Result<CustomAuthStage, CustomAuthRefusal> {
    // A sign-in that is only starting has taken no leg, so the define function decides
    // over an empty session.
    let history = Vec::new();
    let decided = decide(ctx, store, user_pool_id, username, &history, caller, client_metadata)
        .await?;
    match decided {
        lambda_triggers::custom_auth_challenge::Decided::FailAuthentication => {
            Err(CustomAuthRefusal::FailedAuthentication)
        }
        lambda_triggers::custom_auth_challenge::Decided::IssueTokens => {
            let stored = store
                .lock()
                .pool(user_pool_id)
                .and_then(|pool| pool.user(username))
                .map(|user| user.username.clone())
                .ok_or(CustomAuthRefusal::AbsentUser)?;
            Ok(CustomAuthStage::Completed { username: stored })
        }
        lambda_triggers::custom_auth_challenge::Decided::Challenge(challenge_name) => {
            let created = serve(
                ctx,
                store,
                user_pool_id,
                username,
                &challenge_name,
                &history,
                caller,
                client_metadata,
            )
            .await?;
            let guard = &mut *store.lock();
            // The challenge is answerable for the window this app client gives a challenge
            // of its sign-ins, exactly as every other challenge of this service is.
            let (stored, validity) = guard
                .pool(user_pool_id)
                .and_then(|pool| {
                    let stored = pool.user(username).map(|user| user.username.clone())?;
                    let validity = pool.clients.get(client_id)?.auth_session_validity();
                    Some((stored, validity))
                })
                .ok_or(CustomAuthRefusal::Unresolved)?;
            let session = guard.start_session(
                now,
                AuthSession {
                    user_pool_id: user_pool_id.to_string(),
                    client_id: client_id.to_string(),
                    username: stored.clone(),
                    challenge_name: challenge_name.clone(),
                    expires_at: now + validity,
                    // This challenge is answered with whatever the pool's own function
                    // asked for, not with a code anything delivered.
                    code: None,
                    // Outstanding: this session has answered nothing yet.
                    spent: false,
                    // The sign-in is what handed it out.
                    issued_by: SessionIssuer::SignIn,
                },
            );
            guard.start_custom_auth_exchange(
                &session,
                CustomAuthExchange {
                    history,
                    private_challenge_parameters: created.private_challenge_parameters,
                    challenge_metadata: created.challenge_metadata,
                },
            );
            Ok(CustomAuthStage::Challenge {
                challenge_name,
                challenge_parameters: custom_challenge_parameters(
                    &stored,
                    created.public_challenge_parameters,
                ),
                session: Some(session),
            })
        }
    }
}

/// ANSWER the custom challenge the stored session `session_token` is waiting on with
/// `challenge_answer`, and report where the sequence left the sign-in.
///
/// The verify function judges the answer against the private parameters the create
/// function kept for THIS challenge, that judgement becomes one more leg of the sign-in,
/// and the define function is then asked over every leg it has taken: so a rejected answer
/// is refused, challenged again or tolerated exactly as the pool's own function decides,
/// and nothing here judges the answer itself.
///
/// A step that ENDS the sign-in — completed, or failed by the define function — spends the
/// session and drops the exchange; one that leaves another challenge outstanding keeps both,
/// so the sign-in stays on the value it was minted with.
#[allow(clippy::too_many_arguments)]
pub async fn answer_custom_challenge(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    store: &::engine::ServiceState<
        ComAmazonawsCognitoidentityproviderAwscognitoidentityproviderserviceState,
    >,
    session_token: &str,
    session: &AuthSession,
    challenge_answer: &str,
    caller: lambda_triggers::Caller<'_>,
    client_metadata: Option<&HashMap<String, String>>,
) -> Result<CustomAuthStage, CustomAuthRefusal> {
    let exchange = store
        .lock()
        .custom_auth_exchange(session_token)
        .cloned()
        .ok_or(CustomAuthRefusal::Unresolved)?;
    // A sign-in cannot be challenged without limit ([`MAX_CUSTOM_AUTH_LEGS`]): one that has
    // taken that many legs is over, so this response answers nothing, its session carries no
    // further one, and nothing is invoked for it.
    if exchange.history.len() >= MAX_CUSTOM_AUTH_LEGS {
        let guard = &mut *store.lock();
        guard.end_session(session_token);
        guard.end_custom_auth_exchange(session_token);
        return Err(CustomAuthRefusal::LegsExhausted);
    }
    let judged = lambda_triggers::custom_auth_challenge::fire_verify_auth_challenge_response(
        ctx,
        store,
        &session.user_pool_id,
        &session.username,
        &exchange.private_challenge_parameters,
        challenge_answer,
        caller,
        client_metadata,
    )
    .await
    .map_err(CustomAuthRefusal::Trigger)?
    .ok_or(CustomAuthRefusal::TriggerNotConfigured(
        lambda_triggers::custom_auth_challenge::VERIFY_AUTH_CHALLENGE_TRIGGER,
    ))?;
    // The judgement is this leg's own result, so the sign-in the define function decides
    // over is every leg it has taken WITH this one.
    let mut history = exchange.history;
    history.push(ChallengeResult {
        challenge_name: session.challenge_name.clone(),
        challenge_result: judged,
        challenge_metadata: exchange.challenge_metadata,
    });
    let decided = decide(
        ctx,
        store,
        &session.user_pool_id,
        &session.username,
        &history,
        caller,
        client_metadata,
    )
    .await?;
    match decided {
        lambda_triggers::custom_auth_challenge::Decided::FailAuthentication => {
            let guard = &mut *store.lock();
            guard.end_session(session_token);
            guard.end_custom_auth_exchange(session_token);
            Err(CustomAuthRefusal::FailedAuthentication)
        }
        lambda_triggers::custom_auth_challenge::Decided::IssueTokens => {
            let guard = &mut *store.lock();
            guard.end_session(session_token);
            guard.end_custom_auth_exchange(session_token);
            Ok(CustomAuthStage::Completed {
                username: session.username.clone(),
            })
        }
        lambda_triggers::custom_auth_challenge::Decided::Challenge(challenge_name) => {
            let created = serve(
                ctx,
                store,
                &session.user_pool_id,
                &session.username,
                &challenge_name,
                &history,
                caller,
                client_metadata,
            )
            .await?;
            let guard = &mut *store.lock();
            // One sign-in is ONE exchange: the next challenge is outstanding on the
            // session the sign-in already holds, which keeps its token and its window and
            // only moves to the challenge it is now waiting on.
            guard
                .continue_session(session_token, &challenge_name, None)
                .ok_or(CustomAuthRefusal::Unresolved)?;
            guard.start_custom_auth_exchange(
                session_token,
                CustomAuthExchange {
                    history,
                    private_challenge_parameters: created.private_challenge_parameters,
                    challenge_metadata: created.challenge_metadata,
                },
            );
            Ok(CustomAuthStage::Challenge {
                challenge_name,
                challenge_parameters: custom_challenge_parameters(
                    &session.username,
                    created.public_challenge_parameters,
                ),
                session: Some(session_token.to_string()),
            })
        }
    }
}

/// Ask the pool's define function what the sign-in of `username` owes next, over the legs
/// `history` it has taken.
///
/// A pool that configures no define function cannot decide this flow at all, so nothing is
/// decided for it here.
#[allow(clippy::too_many_arguments)]
async fn decide(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    store: &::engine::ServiceState<
        ComAmazonawsCognitoidentityproviderAwscognitoidentityproviderserviceState,
    >,
    user_pool_id: &str,
    username: &str,
    history: &[ChallengeResult],
    caller: lambda_triggers::Caller<'_>,
    client_metadata: Option<&HashMap<String, String>>,
) -> Result<lambda_triggers::custom_auth_challenge::Decided, CustomAuthRefusal> {
    lambda_triggers::custom_auth_challenge::fire_define_auth_challenge(
        ctx,
        store,
        user_pool_id,
        username,
        history,
        caller,
        client_metadata,
    )
    .await
    .map_err(CustomAuthRefusal::Trigger)?
    .ok_or(CustomAuthRefusal::TriggerNotConfigured(
        lambda_triggers::custom_auth_challenge::DEFINE_AUTH_CHALLENGE_TRIGGER,
    ))
}

/// Have the pool's create function serve the challenge `challenge_name` the define
/// function named, for the sign-in of `username`.
///
/// A pool whose define function names a challenge and that configures no create function
/// cannot serve that challenge, so there is none for the caller to answer.
#[allow(clippy::too_many_arguments)]
async fn serve(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    store: &::engine::ServiceState<
        ComAmazonawsCognitoidentityproviderAwscognitoidentityproviderserviceState,
    >,
    user_pool_id: &str,
    username: &str,
    challenge_name: &str,
    history: &[ChallengeResult],
    caller: lambda_triggers::Caller<'_>,
    client_metadata: Option<&HashMap<String, String>>,
) -> Result<lambda_triggers::custom_auth_challenge::Created, CustomAuthRefusal> {
    lambda_triggers::custom_auth_challenge::fire_create_auth_challenge(
        ctx,
        store,
        user_pool_id,
        username,
        challenge_name,
        history,
        caller,
        client_metadata,
    )
    .await
    .map_err(CustomAuthRefusal::Trigger)?
    .ok_or(CustomAuthRefusal::TriggerNotConfigured(
        lambda_triggers::custom_auth_challenge::CREATE_AUTH_CHALLENGE_TRIGGER,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The challenge a custom sign-in is served reports the user it is for beside the
    /// parameters the pool's own function served, and a function that served that entry
    /// itself keeps its value.
    #[test]
    fn a_custom_challenge_reports_the_user_beside_the_served_parameters() {
        // The rows differ along what the create function served: nothing, parameters of
        // its own, and an entry of the name the challenge reports the user under.
        let rows = [
            (
                "a function that served no parameter at all",
                HashMap::new(),
                HashMap::from([(CHALLENGE_USERNAME.to_string(), "ada".to_string())]),
            ),
            (
                "a function that served parameters of its own",
                HashMap::from([("question".to_string(), "4 + 4?".to_string())]),
                HashMap::from([
                    (CHALLENGE_USERNAME.to_string(), "ada".to_string()),
                    ("question".to_string(), "4 + 4?".to_string()),
                ]),
            ),
            (
                "a function that served the username entry itself",
                HashMap::from([(CHALLENGE_USERNAME.to_string(), "ADA".to_string())]),
                HashMap::from([(CHALLENGE_USERNAME.to_string(), "ADA".to_string())]),
            ),
        ];
        for (case, served, expected) in rows {
            let reported = custom_challenge_parameters("ada", served);
            assert_eq!(
                reported, expected,
                "case {case:?}: expected {expected:?}, got {reported:?}"
            );
        }
    }

    /// The refusal of a pool that configures no function for a stage the flow reached
    /// is ONE sentence, naming neither the trigger that is missing nor the pool.
    #[test]
    fn the_configuration_refusal_is_one_sentence() {
        // Every trigger of the sequence, each of which a pool may leave unconfigured.
        let triggers = [
            lambda_triggers::custom_auth_challenge::DEFINE_AUTH_CHALLENGE_TRIGGER,
            lambda_triggers::custom_auth_challenge::CREATE_AUTH_CHALLENGE_TRIGGER,
            lambda_triggers::custom_auth_challenge::VERIFY_AUTH_CHALLENGE_TRIGGER,
        ];
        for trigger in triggers {
            assert!(
                !CUSTOM_AUTH_TRIGGER_NOT_CONFIGURED_MESSAGE.contains(trigger),
                "case {trigger:?}: the sentence names no trigger, got \
                 {CUSTOM_AUTH_TRIGGER_NOT_CONFIGURED_MESSAGE:?}"
            );
        }
    }
}
