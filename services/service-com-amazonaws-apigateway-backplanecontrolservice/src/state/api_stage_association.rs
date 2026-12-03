// SPDX-License-Identifier: CC0-1.0

//! What an `apiStages` entry of a usage plan may name: a stage of an API THIS ACCOUNT HAS,
//! whichever of API Gateway's two API surfaces holds it.
//!
//! A usage plan's limits apply to one stage of one API — "API stages to be associated with
//! the usage plan" — and the API an entry names is addressed by its id alone. An account's
//! APIs are not all REST APIs: an HTTP or WebSocket API is a v2 (`apigatewayv2`) record with
//! its own id and its own stages, and a v2 API's api-key-required routes are metered through
//! a usage plan of THIS service. So an entry's `apiId` is resolved against both surfaces:
//! this service's own stored REST APIs, and — for an id none of them answers to — the v2 APIs
//! of the account, read from the service that owns them over the in-process callback
//! ([`smithy_server_runtime::OperationContext::callback`]), so this crate names no other
//! service's crate, no socket is opened and nothing leaves the process.
//!
//! This service keeps NOTHING of a v2 API: an entry stores the pair the request named, and
//! the question asked here is only whether the account has that API and that stage. Nothing
//! is cached — an API created a moment ago resolves at once, and one that was deleted stops
//! resolving at once — and a hop that could not be MADE at all is evidence of nothing, so it
//! refuses nothing and says so at `warn`.

use super::*;

/// The `NotFoundException` message for an `apiStages` entry whose API resolves and that
/// names no stage OF that API.
///
/// The entry addresses one stage of one API, so this refusal names the association that
/// does not exist — `<apiId>:<stageName>`, the spelling an `apiStages` entry is addressed
/// by. Reached only through [`resolve_api_stage`], which resolves the API identifier
/// first, so the pair is never named for an identifier that resolves to no API at all.
pub fn no_such_api_stage(api_id: &str, stage_name: &str) -> String {
    format!("API Stage not found: {api_id}:{stage_name}")
}

/// Resolve one `apiStages` entry against the account's APIs, in the order the pair's two
/// identifiers are nested in.
///
/// An entry names a stage OF an API, so the API identifier is what is resolved first: an
/// identifier NEITHER surface answers to is refused as the account-qualified identifier
/// sentence this service states for one wherever it resolves an API ([`no_such_rest_api`]),
/// naming that identifier alone; only an API that DOES resolve has its stages looked at,
/// and a stage it does not carry is [`no_such_api_stage`]. Shared by every operation that
/// associates a usage plan with a stage, so the create and the update say the same thing
/// about the same unresolvable entry.
///
/// `rest_apis` is this service's own store, read under its guard. `elsewhere` is what the
/// account's v2 APIs answered about the entries the request named
/// ([`ApiGatewayV2Stages`]), asked before that guard was taken, so an id this service holds
/// no REST API under still resolves when the account has an HTTP or WebSocket API under it.
pub fn resolve_api_stage(
    rest_apis: &BTreeMap<String, RestApiEntry>,
    api_id: &str,
    stage_name: &str,
    elsewhere: &ApiGatewayV2Stages,
) -> Result<(), String> {
    if let Some(api) = rest_apis.get(api_id) {
        if !api.stages.contains_key(stage_name) {
            return Err(no_such_api_stage(api_id, stage_name));
        }
        return Ok(());
    }
    match elsewhere.answer(api_id, stage_name) {
        // The account has an HTTP or WebSocket API under that id, so the entry names an API
        // of this account; whether it names a STAGE of it is the second question, answered
        // exactly as it is for a REST API.
        ApiGatewayV2Answer::Api { holds_stage: true } => Ok(()),
        ApiGatewayV2Answer::Api { holds_stage: false } => {
            Err(no_such_api_stage(api_id, stage_name))
        }
        ApiGatewayV2Answer::NoSuchApi => Err(no_such_rest_api(api_id)),
        // The owner could not be asked at all, which is evidence of nothing: this service
        // holds no API under the id, so that is what the caller is told.
        ApiGatewayV2Answer::NotAsked => Err(no_such_rest_api(api_id)),
    }
}

/// What the owner of the account's v2 APIs answered about one `apiStages` entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiGatewayV2Answer {
    /// The owner could not be asked at all — evidence of nothing.
    NotAsked,
    /// The account has no v2 API under that id.
    NoSuchApi,
    /// It has one, and whether that API holds the stage the entry named.
    Api { holds_stage: bool },
}

/// What the account's v2 APIs answered about every `apiStages` entry one request named.
///
/// Gathered BEFORE this service's store guard is taken, because the question is another
/// service's to answer and the hop is awaited: the answers are then read under the guard,
/// where the entries are resolved ([`resolve_api_stage`]).
#[derive(Debug, Default)]
pub struct ApiGatewayV2Stages(BTreeMap<(String, String), ApiGatewayV2Answer>);

impl ApiGatewayV2Stages {
    /// Ask the account's v2 APIs about each `(apiId, stage)` pair in `entries`, in `region`.
    ///
    /// A pair whose halves are not both named addresses nothing, so it is not asked about;
    /// the same pair named twice is asked about once. An entry is asked about only once per
    /// request, which bounds the hops by the entry count the caller's own request was
    /// already bounded to.
    pub async fn resolved<Entries>(
        ctx: &smithy_server_runtime::OperationContext<'_>,
        region: &str,
        entries: Entries,
    ) -> Self
    where
        Entries: IntoIterator<Item = (String, String)>,
    {
        let asked: BTreeSet<(String, String)> = entries
            .into_iter()
            .filter(|(api_id, stage)| !api_id.is_empty() && !stage.is_empty())
            .collect();
        let mut answers = BTreeMap::new();
        if asked.is_empty() {
            return Self(answers);
        }
        let Some(client) = apigatewayv2(ctx, region) else {
            ::tracing::warn!(
                "the request names no Region label, so the account's v2 APIs cannot be asked \
                 about the stages a usage plan would be associated with"
            );
            for pair in asked {
                answers.insert(pair, ApiGatewayV2Answer::NotAsked);
            }
            return Self(answers);
        };
        for (api_id, stage_name) in asked {
            let answer = answered(&client, &api_id, &stage_name).await;
            answers.insert((api_id, stage_name), answer);
        }
        Self(answers)
    }

    /// What was answered about one entry — [`ApiGatewayV2Answer::NotAsked`] for a pair that
    /// was never asked about, which is evidence of nothing either.
    fn answer(&self, api_id: &str, stage_name: &str) -> ApiGatewayV2Answer {
        self.0
            .get(&(api_id.to_string(), stage_name.to_string()))
            .copied()
            .unwrap_or(ApiGatewayV2Answer::NotAsked)
    }
}

/// Ask the v2 surface whether the account has an API under `api_id`, and whether that API
/// carries the stage `stage_name`.
///
/// Two reads, because the two halves of the pair are two facts: an API the account does not
/// have is the identifier refusal, while an API it has that carries no such stage is the
/// association refusal. A read that FAILED for any other reason leaves the answer
/// [`ApiGatewayV2Answer::NotAsked`], so a hop that could not be made refuses nothing — read
/// through the accessor that ANSWERS whether the failure is a modelled one
/// (`as_service_error`), so a hop that never reached the peer at all degrades to that answer
/// instead of unwinding.
async fn answered(
    client: &::aws_sdk_apigatewayv2::Client,
    api_id: &str,
    stage_name: &str,
) -> ApiGatewayV2Answer {
    match client.get_api().api_id(api_id).send().await {
        Ok(_) => {}
        Err(error) => {
            // A `NotFoundException` is the ANSWER "the account has no such API"; anything
            // else — a modelled failure of another kind, or no answer at all — means the
            // question was not answered.
            let answered_not_found = error
                .as_service_error()
                .is_some_and(::aws_sdk_apigatewayv2::operation::get_api::GetApiError::is_not_found_exception);
            if answered_not_found {
                return ApiGatewayV2Answer::NoSuchApi;
            }
            ::tracing::warn!(
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "an apiStages entry's apiId could not be resolved against the account's v2 APIs"
            );
            return ApiGatewayV2Answer::NotAsked;
        }
    }
    match client
        .get_stage()
        .api_id(api_id)
        .stage_name(stage_name)
        .send()
        .await
    {
        Ok(_) => ApiGatewayV2Answer::Api { holds_stage: true },
        Err(error) => {
            let answered_not_found = error
                .as_service_error()
                .is_some_and(::aws_sdk_apigatewayv2::operation::get_stage::GetStageError::is_not_found_exception);
            if answered_not_found {
                return ApiGatewayV2Answer::Api { holds_stage: false };
            }
            ::tracing::warn!(
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "an apiStages entry's stage could not be resolved against the v2 API holding it"
            );
            ApiGatewayV2Answer::NotAsked
        }
    }
}

/// An AWS SDK client for API Gateway v2 over the in-process callback into this same
/// emulator.
///
/// `region` is the Region the caller signed for, so the question is asked in the Region the
/// request addressed. The endpoint URL is only the address the callback's transport routes on
/// IN PROCESS. The credentials are the callback's, which sign this in-process hop and never
/// appear in a response.
///
/// The Region a request is signed for is CALLER-SUPPLIED text and here it would end up in an
/// endpoint URL's authority, so it is read as a Region LABEL
/// ([`::service_common::arn::region_label`], the one place this tree states that grammar)
/// instead of being interpolated as given: `None` for a value that would name an authority
/// the caller chose rather than the peer service this emulator asks. The client is configured
/// exactly as this crate's other in-process clients are (see [`super::vpc_endpoints`]).
fn apigatewayv2(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
) -> Option<::aws_sdk_apigatewayv2::Client> {
    let region = ::service_common::arn::region_label(region)?;
    let config = ::aws_sdk_apigatewayv2::Config::builder()
        .behavior_version(::aws_sdk_apigatewayv2::config::BehaviorVersion::latest())
        .http_client(ctx.callback().http_client())
        .credentials_provider(ctx.callback().aws_credentials_provider())
        .region(::aws_sdk_apigatewayv2::config::Region::new(
            region.to_string(),
        ))
        .endpoint_url(format!("https://apigateway.{region}.amazonaws.com"))
        // The transport is in-process: there is nothing to retry, time out or watch for a
        // stalled stream, and each of those would need a sleep implementation this client is
        // not given. The same goes for caching the identity: the credentials the callback
        // hands over are used directly.
        .retry_config(::aws_sdk_apigatewayv2::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_apigatewayv2::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_apigatewayv2::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_apigatewayv2::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    Some(::aws_sdk_apigatewayv2::Client::from_conf(config))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One REST API of the account carrying `stages`.
    fn rest_apis(stages: &[&str]) -> BTreeMap<String, RestApiEntry> {
        let mut api = RestApiEntry::default();
        for stage in stages {
            api.stages
                .insert((*stage).to_string(), StageEntry::default());
        }
        [("rest-one".to_string(), api)].into_iter().collect()
    }

    /// The answers a request's entries were given, as a gathered set.
    fn elsewhere(rows: &[(&str, &str, ApiGatewayV2Answer)]) -> ApiGatewayV2Stages {
        ApiGatewayV2Stages(
            rows.iter()
                .map(|(api_id, stage, answer)| {
                    (((*api_id).to_string(), (*stage).to_string()), *answer)
                })
                .collect(),
        )
    }

    /// RULE: an entry resolves against EITHER of the account's API surfaces, and whichever
    /// half of the pair is unresolvable decides the sentence.
    #[test]
    fn an_entry_resolves_against_either_of_the_accounts_api_surfaces() {
        let apis = rest_apis(&["prod", "beta"]);
        let answers = elsewhere(&[
            ("v2-one", "prod", ApiGatewayV2Answer::Api { holds_stage: true }),
            (
                "v2-one",
                "nosuchstage",
                ApiGatewayV2Answer::Api { holds_stage: false },
            ),
            ("v2-none", "prod", ApiGatewayV2Answer::NoSuchApi),
            ("v2-silent", "prod", ApiGatewayV2Answer::NotAsked),
        ]);
        // (case, apiId, stage, the expected outcome)
        let cases: [(&str, &str, &str, Result<(), String>); 7] = [
            ("a REST API and a stage it holds", "rest-one", "prod", Ok(())),
            ("the same API's other stage", "rest-one", "beta", Ok(())),
            (
                "a REST API and a stage it does not hold",
                "rest-one",
                "nosuchstage",
                Err(no_such_api_stage("rest-one", "nosuchstage")),
            ),
            (
                "a v2 API and a stage it holds",
                "v2-one",
                "prod",
                Ok(()),
            ),
            (
                "a v2 API and a stage it does not hold",
                "v2-one",
                "nosuchstage",
                Err(no_such_api_stage("v2-one", "nosuchstage")),
            ),
            (
                "an id neither surface answers to",
                "v2-none",
                "prod",
                Err(no_such_rest_api("v2-none")),
            ),
            (
                "an id this service holds nothing under, whose owner was not asked",
                "v2-silent",
                "prod",
                Err(no_such_rest_api("v2-silent")),
            ),
        ];
        for (case, api_id, stage, expected) in cases {
            let resolved = resolve_api_stage(&apis, api_id, stage, &answers);
            assert_eq!(
                resolved, expected,
                "case {case:?}: expected {expected:?}, got {resolved:?}"
            );
        }
    }

    /// A pair that was never asked about is evidence of nothing.
    #[test]
    fn an_entry_nothing_was_asked_about_reads_as_unanswered() {
        let answers = ApiGatewayV2Stages::default();
        assert_eq!(
            answers.answer("any", "prod"),
            ApiGatewayV2Answer::NotAsked,
            "an entry no hop was made for must read as unanswered"
        );
    }
}
