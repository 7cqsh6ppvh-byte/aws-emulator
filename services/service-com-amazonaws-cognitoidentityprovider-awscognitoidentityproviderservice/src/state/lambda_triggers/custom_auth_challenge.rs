// SPDX-License-Identifier: CC0-1.0

//! The three triggers of the custom authentication challenge sequence: the one place a
//! pool's `LambdaConfig.DefineAuthChallenge`, `CreateAuthChallenge` and
//! `VerifyAuthChallengeResponse` members become invocations of the functions they name.
//!
//! Each member names "one of three triggers in the sequence of the custom authentication
//! challenge triggers" (`LambdaConfigType$DefineAuthChallenge`,
//! `LambdaConfigType$CreateAuthChallenge` and
//! `LambdaConfigType$VerifyAuthChallengeResponse` in this service's model), and the three
//! divide the sign-in between them: the define function DECIDES what the sign-in owes next,
//! the create function SERVES the challenge it named, and the verify function JUDGES the
//! answer a response carried. None of those outcomes exists until its function has answered,
//! so all three GATE the operation that fired them ([`super::invoke_gating`]) and this module
//! invents no verdict for an invocation that reached no function.
//!
//! The work splits the way every other trigger of this service does ([`super`]): a builder
//! resolves the member and builds the event from the pool read under the state lock, and the
//! `fire_` functions perform the invocation once that lock is RELEASED. The order the three
//! run in, and what each answer moves, is [`crate::state::custom_auth`].

use std::collections::HashMap;

use ::serde_json::{Map, Value};

use super::{Caller, Dispatch, Failure};
use crate::state::{ChallengeResult, UserPool};

/// The trigger whose configured function every define-auth-challenge event is delivered
/// to, as a failure of that trigger names it ([`super::failure_message`]).
pub const DEFINE_AUTH_CHALLENGE_TRIGGER: &str = "DefineAuthChallenge";

/// The trigger whose configured function every create-auth-challenge event is delivered to.
pub const CREATE_AUTH_CHALLENGE_TRIGGER: &str = "CreateAuthChallenge";

/// The trigger whose configured function every verify-auth-challenge-response event is
/// delivered to.
pub const VERIFY_AUTH_CHALLENGE_TRIGGER: &str = "VerifyAuthChallengeResponse";

/// The one `triggerSource` a define-auth-challenge event carries: the trigger's name and
/// the stage that reached it, which for each of these three is the sign-in itself.
const DEFINE_AUTH_CHALLENGE_SOURCE: &str = "DefineAuthChallenge_Authentication";

/// The one `triggerSource` a create-auth-challenge event carries.
const CREATE_AUTH_CHALLENGE_SOURCE: &str = "CreateAuthChallenge_Authentication";

/// The one `triggerSource` a verify-auth-challenge-response event carries.
const VERIFY_AUTH_CHALLENGE_SOURCE: &str = "VerifyAuthChallengeResponse_Authentication";

/// The event member carrying the legs this sign-in has already taken, oldest first.
const SESSION_MEMBER: &str = "session";

/// The event member naming the challenge the sequence is serving.
const CHALLENGE_NAME_MEMBER: &str = "challengeName";

/// The event member reporting whether the pool holds a user under the name the sign-in
/// presented, as the pre-authentication event reports the same fact.
const USER_NOT_FOUND_MEMBER: &str = "userNotFound";

/// The response member a define function ends the sign-in on a failure with.
const FAIL_AUTHENTICATION_MEMBER: &str = "failAuthentication";

/// The response member a define function completes the sign-in with.
const ISSUE_TOKENS_MEMBER: &str = "issueTokens";

/// The response member a create function serves the challenge's own parameters in, which
/// are the `ChallengeParameters` the caller is answered with.
const PUBLIC_PARAMETERS_MEMBER: &str = "publicChallengeParameters";

/// The response member a create function keeps the challenge's answer in, which the caller
/// never sees and the verify function is handed back.
const PRIVATE_PARAMETERS_MEMBER: &str = "privateChallengeParameters";

/// The response member a create function records this leg's own metadata in, which the
/// define function reads back as part of the session.
const CHALLENGE_METADATA_MEMBER: &str = "challengeMetadata";

/// The event member the answer a response carried is delivered to the verify function in.
const CHALLENGE_ANSWER_MEMBER: &str = "challengeAnswer";

/// The response member a verify function reports its judgement of the answer in.
const ANSWER_CORRECT_MEMBER: &str = "answerCorrect";

/// What a returning define function decided the sign-in owes next.
///
/// The three are exclusive, and a failure is read before a completion: a function that both
/// fails the sign-in and asks for tokens has refused it, since the tokens of a sign-in that
/// failed are tokens nothing authenticated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decided {
    /// The sign-in is over and refused.
    FailAuthentication,
    /// The sign-in is complete, so the tokens are what the caller gets.
    IssueTokens,
    /// Another challenge stands between this sign-in and its tokens: the one the function
    /// named, which the create function then serves.
    Challenge(String),
}

/// What a returning create function served for the challenge it was asked to create.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Created {
    /// The challenge's own parameters, which are the `ChallengeParameters` the caller is
    /// answered with.
    pub public_challenge_parameters: HashMap<String, String>,
    /// What answering the challenge is judged against, which the caller never sees: the
    /// verify function is handed it back with the answer.
    pub private_challenge_parameters: HashMap<String, String>,
    /// This leg's own metadata, which the define function reads back as part of the
    /// session.
    pub challenge_metadata: Option<String>,
}

/// The define-auth-challenge invocation a custom sign-in of `username` in `pool` owes, or
/// `None` when the pool configures no define-auth-challenge function.
///
/// `history` is every leg this sign-in has already taken, oldest first, which is what the
/// function decides over: the first call of a sign-in carries none.
///
/// Built while the caller still holds the state lock, and invoked once that lock is
/// released.
#[must_use]
pub fn define_auth_challenge(
    pool: &UserPool,
    username: &str,
    history: &[ChallengeResult],
    caller: Caller<'_>,
    client_metadata: Option<&HashMap<String, String>>,
) -> Option<Dispatch> {
    let function_arn = configured(pool.lambda_config.define_auth_challenge.as_deref())?;
    let mut members = Map::new();
    members.insert(SESSION_MEMBER.to_string(), session_members(history));
    let event = stage_event(
        pool,
        username,
        DEFINE_AUTH_CHALLENGE_SOURCE,
        caller,
        client_metadata,
        members,
    );
    Some(super::dispatch(
        pool,
        function_arn,
        DEFINE_AUTH_CHALLENGE_TRIGGER,
        event,
    ))
}

/// The create-auth-challenge invocation serving the challenge `challenge_name` of a custom
/// sign-in of `username` in `pool` owes, or `None` when the pool configures no
/// create-auth-challenge function.
#[must_use]
pub fn create_auth_challenge(
    pool: &UserPool,
    username: &str,
    challenge_name: &str,
    history: &[ChallengeResult],
    caller: Caller<'_>,
    client_metadata: Option<&HashMap<String, String>>,
) -> Option<Dispatch> {
    let function_arn = configured(pool.lambda_config.create_auth_challenge.as_deref())?;
    let mut members = Map::new();
    // The challenge the define function named: the function creates THAT challenge, so
    // the name it was decided under is part of the event.
    members.insert(
        CHALLENGE_NAME_MEMBER.to_string(),
        Value::String(challenge_name.to_string()),
    );
    members.insert(SESSION_MEMBER.to_string(), session_members(history));
    let event = stage_event(
        pool,
        username,
        CREATE_AUTH_CHALLENGE_SOURCE,
        caller,
        client_metadata,
        members,
    );
    Some(super::dispatch(
        pool,
        function_arn,
        CREATE_AUTH_CHALLENGE_TRIGGER,
        event,
    ))
}

/// The verify-auth-challenge-response invocation judging `challenge_answer` against
/// `private_challenge_parameters`, for a custom sign-in of `username` in `pool`, or `None`
/// when the pool configures no verify-auth-challenge-response function.
#[must_use]
pub fn verify_auth_challenge_response(
    pool: &UserPool,
    username: &str,
    private_challenge_parameters: &HashMap<String, String>,
    challenge_answer: &str,
    caller: Caller<'_>,
    client_metadata: Option<&HashMap<String, String>>,
) -> Option<Dispatch> {
    let function_arn = configured(
        pool.lambda_config
            .verify_auth_challenge_response
            .as_deref(),
    )?;
    let mut members = Map::new();
    // What the create function kept for this challenge, handed back: the answer is judged
    // against the challenge that was served, not against one the function recomputes.
    members.insert(
        PRIVATE_PARAMETERS_MEMBER.to_string(),
        Value::Object(super::metadata_members(private_challenge_parameters)),
    );
    members.insert(
        CHALLENGE_ANSWER_MEMBER.to_string(),
        Value::String(challenge_answer.to_string()),
    );
    let event = stage_event(
        pool,
        username,
        VERIFY_AUTH_CHALLENGE_SOURCE,
        caller,
        client_metadata,
        members,
    );
    Some(super::dispatch(
        pool,
        function_arn,
        VERIFY_AUTH_CHALLENGE_TRIGGER,
        event,
    ))
}

/// The function a `LambdaConfig` member names, or `None` for a member it configures
/// nothing in: a member carrying no text names no function, so it is the same unconfigured
/// trigger as one that is absent.
fn configured(member: Option<&str>) -> Option<String> {
    member
        .filter(|arn| !arn.is_empty())
        .map(ToString::to_string)
}

/// The event one stage of this sequence is invoked with: the event every user-pool trigger
/// carries ([`super::event`]) plus the `userNotFound` member these stages report, since a
/// sign-in's name is one the pool either holds a user under or does not.
fn stage_event(
    pool: &UserPool,
    username: &str,
    trigger_source: &str,
    caller: Caller<'_>,
    client_metadata: Option<&HashMap<String, String>>,
    mut members: Map<String, Value>,
) -> Value {
    // The stage is the sign-in attempt itself, so a name the pool holds a user under is
    // the stored user and one it holds nobody under is the name alone.
    let subject = match pool.user(username) {
        Some(user) => super::Subject::Stored(user),
        None => super::Subject::NotFound(username),
    };
    members.insert(
        USER_NOT_FOUND_MEMBER.to_string(),
        Value::Bool(pool.user(username).is_none()),
    );
    super::event(
        pool,
        subject,
        trigger_source,
        super::EVENT_VERSION,
        caller,
        client_metadata,
        members,
    )
}

/// The legs a sign-in has already taken, as the `session` member of an event reports them:
/// one entry per leg, oldest first, each naming the challenge it was, what the verify
/// function judged the answer to be, and the metadata the create function recorded for it.
fn session_members(history: &[ChallengeResult]) -> Value {
    Value::Array(
        history
            .iter()
            .map(|leg| {
                let mut entry = Map::new();
                entry.insert(
                    CHALLENGE_NAME_MEMBER.to_string(),
                    Value::String(leg.challenge_name.clone()),
                );
                entry.insert(
                    "challengeResult".to_string(),
                    Value::Bool(leg.challenge_result),
                );
                if let Some(metadata) = leg.challenge_metadata.as_deref() {
                    entry.insert(
                        CHALLENGE_METADATA_MEMBER.to_string(),
                        Value::String(metadata.to_string()),
                    );
                }
                Value::Object(entry)
            })
            .collect(),
    )
}

/// Fire the define-auth-challenge trigger of a custom sign-in of `username` in
/// `user_pool_id`, and report what it decided the sign-in owes next.
///
/// `None` is a pool that configures no such function: nothing was invoked, so nothing
/// decided — which the caller reports rather than deciding the sign-in itself.
///
/// Locks exactly as every other trigger of this service does: the pool is read under a lock
/// of its own, which is released before the invocation.
pub async fn fire_define_auth_challenge(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    store: &::engine::ServiceState<super::State>,
    user_pool_id: &str,
    username: &str,
    history: &[ChallengeResult],
    caller: Caller<'_>,
    client_metadata: Option<&HashMap<String, String>>,
) -> Result<Option<Decided>, Failure> {
    let dispatch = {
        let guard = store.lock();
        let Some(pool) = guard.pool(user_pool_id) else {
            return Ok(None);
        };
        define_auth_challenge(pool, username, history, caller, client_metadata)
    };
    match dispatch {
        Some(dispatch) => {
            let answered = super::invoke_gating(ctx, &dispatch).await?;
            decided(&answered).map(Some)
        }
        None => Ok(None),
    }
}

/// Fire the create-auth-challenge trigger for the challenge `challenge_name` of a custom
/// sign-in of `username` in `user_pool_id`, and report what it served.
///
/// `None` is a pool that configures no such function, so there is no challenge to serve.
#[allow(clippy::too_many_arguments)]
pub async fn fire_create_auth_challenge(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    store: &::engine::ServiceState<super::State>,
    user_pool_id: &str,
    username: &str,
    challenge_name: &str,
    history: &[ChallengeResult],
    caller: Caller<'_>,
    client_metadata: Option<&HashMap<String, String>>,
) -> Result<Option<Created>, Failure> {
    let dispatch = {
        let guard = store.lock();
        let Some(pool) = guard.pool(user_pool_id) else {
            return Ok(None);
        };
        create_auth_challenge(
            pool,
            username,
            challenge_name,
            history,
            caller,
            client_metadata,
        )
    };
    match dispatch {
        Some(dispatch) => {
            let answered = super::invoke_gating(ctx, &dispatch).await?;
            created(&answered).map(Some)
        }
        None => Ok(None),
    }
}

/// Fire the verify-auth-challenge-response trigger of a custom sign-in of `username` in
/// `user_pool_id`, and report whether the function judged the answer correct.
///
/// `None` is a pool that configures no such function, so nothing judged the answer.
#[allow(clippy::too_many_arguments)]
pub async fn fire_verify_auth_challenge_response(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    store: &::engine::ServiceState<super::State>,
    user_pool_id: &str,
    username: &str,
    private_challenge_parameters: &HashMap<String, String>,
    challenge_answer: &str,
    caller: Caller<'_>,
    client_metadata: Option<&HashMap<String, String>>,
) -> Result<Option<bool>, Failure> {
    let dispatch = {
        let guard = store.lock();
        let Some(pool) = guard.pool(user_pool_id) else {
            return Ok(None);
        };
        verify_auth_challenge_response(
            pool,
            username,
            private_challenge_parameters,
            challenge_answer,
            caller,
            client_metadata,
        )
    };
    match dispatch {
        Some(dispatch) => {
            let answered = super::invoke_gating(ctx, &dispatch).await?;
            answer_correct(&answered).map(Some)
        }
        None => Ok(None),
    }
}

/// What a define function's answer decided, read out of the event it returned.
///
/// The members are read in the types the trigger contract states them in: the two switches
/// as booleans and the challenge as text. A function that set neither switch and named no
/// challenge decided nothing the sign-in can proceed on, and neither did one that stated a
/// member in another type — Amazon Cognito "encounters an invalid Lambda response" (this
/// service's model for `InvalidLambdaResponseException`), so nothing is read out of it and
/// no verdict is invented for it.
fn decided(answered: &Value) -> Result<Decided, Failure> {
    if asked(answered, FAIL_AUTHENTICATION_MEMBER)? {
        return Ok(Decided::FailAuthentication);
    }
    if asked(answered, ISSUE_TOKENS_MEMBER)? {
        return Ok(Decided::IssueTokens);
    }
    match answered_member(answered, CHALLENGE_NAME_MEMBER) {
        Some(Value::String(named)) if !named.is_empty() => Ok(Decided::Challenge(named.clone())),
        _ => Err(unrecognized()),
    }
}

/// What a create function served, read out of the event it returned.
///
/// Each parameter map is read as the map the trigger contract states it to be, and a
/// member the answer left out serves nothing. A member answered as anything but an object
/// carries no parameters to read, so there is no challenge in the answer to serve.
fn created(answered: &Value) -> Result<Created, Failure> {
    Ok(Created {
        public_challenge_parameters: parameters(answered, PUBLIC_PARAMETERS_MEMBER)?,
        private_challenge_parameters: parameters(answered, PRIVATE_PARAMETERS_MEMBER)?,
        challenge_metadata: match answered_member(answered, CHALLENGE_METADATA_MEMBER) {
            Some(Value::String(metadata)) => Some(metadata.clone()),
            None | Some(Value::Null) => None,
            Some(_) => return Err(unrecognized()),
        },
    })
}

/// Whether a verify function judged the answer correct, read out of the event it returned.
///
/// The member is read as the boolean the trigger contract states it to be: a function that
/// left it out judged no answer correct, which is the event as it was delivered, and one
/// that stated it in another type reported no judgement at all.
fn answer_correct(answered: &Value) -> Result<bool, Failure> {
    asked(answered, ANSWER_CORRECT_MEMBER)
}

/// The boolean response member `member` of an answered event: `false` where the answer
/// left it out, and no verdict at all where the answer stated it as something else.
fn asked(answered: &Value, member: &str) -> Result<bool, Failure> {
    match answered_member(answered, member) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(asked)) => Ok(*asked),
        Some(_) => Err(unrecognized()),
    }
}

/// The text-valued map the response member `member` of an answered event carries: empty
/// where the answer left it out, the entries where it carries an object of text, and no map
/// at all where it states the member — or any entry of it — as something else.
///
/// Read as strictly as the member itself: a parameter map is a map of text, so an entry
/// carrying anything else is no parameter of the challenge, and dropping it would change
/// what the caller is served or what the answer is judged against.
fn parameters(answered: &Value, member: &str) -> Result<HashMap<String, String>, Failure> {
    match answered_member(answered, member) {
        None | Some(Value::Null) => Ok(HashMap::new()),
        Some(Value::Object(entries)) => entries
            .iter()
            .map(|(name, value)| match value.as_str() {
                Some(text) => Ok((name.clone(), text.to_string())),
                None => Err(unrecognized()),
            })
            .collect(),
        Some(_) => Err(unrecognized()),
    }
}

/// The response member `member` of the event a function answered with.
fn answered_member<'answer>(answered: &'answer Value, member: &str) -> Option<&'answer Value> {
    answered.get(super::RESPONSE_HALF)?.get(member)
}

/// The failure an answer this service cannot read a verdict out of amounts to, worded the
/// one way every trigger of this service words it.
fn unrecognized() -> Failure {
    Failure::Unrecognized(super::UNRECOGNIZABLE_OUTPUT_MESSAGE.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One row of the define table: the case, the response half the function answered
    /// with, and what that answer decided.
    type DecidedRow = (&'static str, Value, Result<Decided, Failure>);

    /// What a define function's answer decides: the failure before the completion, the
    /// challenge it named when it set neither switch, and nothing readable otherwise.
    #[test]
    fn the_define_answer_decides_what_the_sign_in_owes() {
        let rows: [DecidedRow; 8] = [
            (
                "a function that failed the authentication",
                ::serde_json::json!({ "failAuthentication": true }),
                Ok(Decided::FailAuthentication),
            ),
            (
                "a function that issued the tokens",
                ::serde_json::json!({ "issueTokens": true }),
                Ok(Decided::IssueTokens),
            ),
            (
                "a function that both failed and issued",
                ::serde_json::json!({ "failAuthentication": true, "issueTokens": true }),
                Ok(Decided::FailAuthentication),
            ),
            (
                "a function that named another challenge",
                ::serde_json::json!({
                    "challengeName": "CUSTOM_CHALLENGE",
                    "issueTokens": false,
                    "failAuthentication": false,
                }),
                Ok(Decided::Challenge("CUSTOM_CHALLENGE".to_string())),
            ),
            (
                "a function that named a challenge of its own",
                ::serde_json::json!({ "challengeName": "PROVE_IT" }),
                Ok(Decided::Challenge("PROVE_IT".to_string())),
            ),
            (
                "a function that answered the event as delivered",
                ::serde_json::json!({}),
                Err(unrecognized()),
            ),
            (
                "a function that named an empty challenge",
                ::serde_json::json!({ "challengeName": "" }),
                Err(unrecognized()),
            ),
            (
                "a function that stated a switch as text",
                ::serde_json::json!({ "issueTokens": "true" }),
                Err(unrecognized()),
            ),
        ];
        for (case, response, expected) in rows {
            let answered = ::serde_json::json!({ "response": response });
            let read = decided(&answered);
            assert_eq!(
                read, expected,
                "case {case:?}: expected {expected:?}, got {read:?}"
            );
        }
    }

    /// What a create function's answer serves: the two parameter maps as text, the leg's
    /// metadata, and nothing for a member it left out.
    #[test]
    fn the_create_answer_serves_the_challenge_it_was_asked_for() {
        let rows = [
            (
                "a function that served both maps and its metadata",
                ::serde_json::json!({
                    "publicChallengeParameters": { "question": "4 + 4?" },
                    "privateChallengeParameters": { "answer": "8" },
                    "challengeMetadata": "ARITHMETIC",
                }),
                Created {
                    public_challenge_parameters: HashMap::from([(
                        "question".to_string(),
                        "4 + 4?".to_string(),
                    )]),
                    private_challenge_parameters: HashMap::from([(
                        "answer".to_string(),
                        "8".to_string(),
                    )]),
                    challenge_metadata: Some("ARITHMETIC".to_string()),
                },
            ),
            (
                "a function that served nothing at all",
                ::serde_json::json!({}),
                Created::default(),
            ),
        ];
        for (case, response, expected) in rows {
            let answered = ::serde_json::json!({ "response": response });
            let read = created(&answered);
            assert_eq!(
                read,
                Ok(expected.clone()),
                "case {case:?}: expected {expected:?}, got {read:?}"
            );
        }
    }

    /// A create answer whose parameter member is not an object carries no challenge.
    #[test]
    fn a_create_answer_whose_parameters_are_not_a_map_cannot_be_read() {
        let rows = [
            (
                "public parameters answered as text",
                ::serde_json::json!({ "publicChallengeParameters": "question" }),
            ),
            (
                "private parameters answered as a list",
                ::serde_json::json!({ "privateChallengeParameters": ["answer"] }),
            ),
            (
                "the metadata answered as a number",
                ::serde_json::json!({ "challengeMetadata": 8 }),
            ),
            (
                "a public parameter whose value is not text",
                ::serde_json::json!({ "publicChallengeParameters": { "tries": 3 } }),
            ),
            (
                "a private parameter whose value is not text",
                ::serde_json::json!({ "privateChallengeParameters": { "answer": null } }),
            ),
        ];
        for (case, response) in rows {
            let answered = ::serde_json::json!({ "response": response });
            let read = created(&answered);
            assert_eq!(
                read,
                Err(unrecognized()),
                "case {case:?}: expected an answer that cannot be read, got {read:?}"
            );
        }
    }

    /// What a verify function's judgement amounts to: the boolean it stated, `false` for a
    /// member it left out, and no judgement for one stated in another type.
    #[test]
    fn the_verify_answer_is_the_judgement_of_the_answer() {
        let rows = [
            (
                "a function that accepted the answer",
                ::serde_json::json!({ "answerCorrect": true }),
                Ok(true),
            ),
            (
                "a function that rejected the answer",
                ::serde_json::json!({ "answerCorrect": false }),
                Ok(false),
            ),
            (
                "a function that judged nothing",
                ::serde_json::json!({}),
                Ok(false),
            ),
            (
                "a function that stated its judgement as text",
                ::serde_json::json!({ "answerCorrect": "true" }),
                Err(unrecognized()),
            ),
        ];
        for (case, response, expected) in rows {
            let answered = ::serde_json::json!({ "response": response });
            let read = answer_correct(&answered);
            assert_eq!(
                read, expected,
                "case {case:?}: expected {expected:?}, got {read:?}"
            );
        }
    }

    /// The `session` member reports one entry per leg, oldest first, with the metadata of
    /// a leg that recorded one and none for a leg that did not.
    #[test]
    fn the_session_member_reports_every_leg_the_sign_in_took() {
        let history = vec![
            ChallengeResult {
                challenge_name: "CUSTOM_CHALLENGE".to_string(),
                challenge_result: false,
                challenge_metadata: Some("FIRST".to_string()),
            },
            ChallengeResult {
                challenge_name: "CUSTOM_CHALLENGE".to_string(),
                challenge_result: true,
                challenge_metadata: None,
            },
        ];
        let reported = session_members(&history);
        let expected = ::serde_json::json!([
            {
                "challengeName": "CUSTOM_CHALLENGE",
                "challengeResult": false,
                "challengeMetadata": "FIRST",
            },
            { "challengeName": "CUSTOM_CHALLENGE", "challengeResult": true },
        ]);
        assert_eq!(
            reported, expected,
            "case {history:?}: expected {expected}, got {reported}"
        );
        let empty = session_members(&[]);
        assert_eq!(
            empty,
            ::serde_json::json!([]),
            "case \"a sign-in that has taken no leg yet\": expected an empty list, got {empty}"
        );
    }
}
