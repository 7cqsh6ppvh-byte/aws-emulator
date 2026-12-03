// SPDX-License-Identifier: CC0-1.0

//! The SENTIMENT of one utterance, where the addressed alias has it detected.
//!
//! Detecting it is not this service's own work: `sentimentAnalysisSettings`
//! "sets whether Amazon Lex uses Amazon Comprehend to detect the sentiment of
//! user utterances" (the control plane's own model), and the runtime's
//! `Interpretation$sentimentResponse` is "the sentiment expressed in an
//! utterance … the result of the analysis" Amazon Comprehend returned. So the
//! reading reported here is Amazon Comprehend's: the utterance is handed to
//! `DetectSentiment` through the in-process transport the framework hands this
//! crate ([`smithy_server_runtime::OperationContext::callback`]) — nothing is
//! dialled and no connection is opened — and what a turn reports is what that
//! service answered.
//!
//! WHETHER it happens is a property of the ALIAS the turn was addressed to, the
//! same way the code hook is ([`super::code_hook`]): one alias of a bot version
//! may have its utterances analysed while another does not, so the setting is
//! resolved from the addressed alias and a turn whose alias leaves it off
//! reports no sentiment at all rather than a neutral one.
//!
//! The reading is of the WORDS, so it belongs to the utterance and not to any
//! one intent: every interpretation of the turn carries the one reading
//! ([`super::nlu::interpret`]), and so does the code-hook event built from them.
//!
//! What is handed over is bounded before the turn gets here: the utterance is at
//! most [`super::MAX_UTTERANCE_CHARS`] characters, both encodings of a turn
//! applying that bound before anything is interpreted, and what comes back is the
//! modelled `SentimentResponse` — one label and four confidences — so neither
//! side of the analysis grows with what a caller sends.

use service_com_amazonaws_lexmodelsv2_lexmodelbuildingservicev2 as lexmodels;

use crate::ops::types::{SentimentResponse, SentimentScore};

/// Does the alias `bot_alias_id` of `bot_id` have the sentiment of an utterance
/// detected?
///
/// "Sets whether Amazon Lex uses Amazon Comprehend to detect the sentiment of
/// user utterances" (`SentimentAnalysisSettings$detectSentiment`), whose own
/// default is `false`: an alias that carries no settings at all, or settings
/// that leave the flag off, has nothing detected.
pub fn alias_detects_sentiment<Eng: Send + Sync + 'static>(
    engine: &Eng,
    bot_id: &str,
    bot_alias_id: &str,
) -> bool {
    let Some(control_plane) = lexmodels::state::service_state(engine) else {
        return false;
    };
    let control_plane = control_plane.lock();
    control_plane
        .bot_aliases
        .get(&lexmodels::state::bot_alias_key(bot_id, bot_alias_id))
        .and_then(|alias| alias.sentiment_analysis_settings.as_ref())
        .is_some_and(|settings| settings.detect_sentiment)
}

/// The language Amazon Comprehend reads `locale_id` as, or `None` for a locale
/// whose language it does not analyse.
///
/// A Lex V2 locale id is a language and a region (`en_US`, `pt_BR`), while
/// `DetectSentiment`'s `LanguageCode` is a language alone and admits only the
/// members its own enum declares — so the language subtag is what the analysis
/// is asked for, and a locale in a language that enum does not hold is one
/// Amazon Comprehend reads no sentiment in. The accepted set is read off the
/// generated enum rather than written out here, so it is Amazon Comprehend's
/// own list.
fn comprehend_language(locale_id: &str) -> Option<String> {
    let language = locale_id
        .split(['_', '-'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    ::aws_sdk_comprehend::types::LanguageCode::values()
        .contains(&language.as_str())
        .then_some(language)}

/// Amazon Comprehend could not read the sentiment of the utterance, so what the
/// turn is to report for it is unknown.
///
/// A failure of the DEPENDENCY the turn reached rather than of the request: the
/// alias asked for the analysis, so answering the turn without one would report
/// an utterance as carrying no sentiment when nothing has read it.
#[derive(Debug, Clone)]
pub struct SentimentUnavailable {
    detail: String,
}

impl SentimentUnavailable {
    /// The sentence the refusal carries. Its wording is this emulator's own:
    /// what Amazon Lex V2 answers when Amazon Comprehend cannot be reached is
    /// not a sentence this service has a recorded or documented form of, and
    /// what it states is built from the request and this emulator's own state.
    pub fn message(&self) -> String {
        format!(
            "The sentiment of the utterance could not be detected by Amazon Comprehend: {}",
            self.detail
        )
    }
}

/// The sentiment of `text` as the turn reports it: Amazon Comprehend's reading
/// where the addressed alias asks for one, and `None` where it does not.
pub async fn utterance_sentiment<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &smithy_server_runtime::OperationContext<'_>,
    bot_id: &str,
    bot_alias_id: &str,
    locale_id: &str,
    text: &str,
) -> Result<Option<SentimentResponse>, SentimentUnavailable> {
    if !alias_detects_sentiment(engine, bot_id, bot_alias_id) {
        return Ok(None);
    }
    let Some(language_code) = comprehend_language(locale_id) else {
        return Ok(None);
    };
    let detected = comprehend_client(ctx)
        .detect_sentiment()
        .text(text)
        .language_code(::aws_sdk_comprehend::types::LanguageCode::from(
            language_code.as_str(),
        ))
        .send()
        .await
        .map_err(|error| {
            use ::aws_smithy_types::error::metadata::ProvideErrorMetadata;
            SentimentUnavailable {
                detail: error
                    .message()
                    .map(str::to_string)
                    .unwrap_or_else(|| error.code().unwrap_or("Unknown").to_string()),
            }
        })?;
    Ok(Some(SentimentResponse {
        // "The overall sentiment expressed in the user's response … based on the
        // analysis by Amazon Comprehend" (`SentimentResponse$sentiment`), and
        // the individual confidences beside it, each reported exactly as that
        // analysis answered.
        sentiment: detected.sentiment.map(|sentiment| sentiment.as_str().to_string()),
        sentiment_score: detected.sentiment_score.map(|score| SentimentScore {
            positive: f64::from(score.positive.unwrap_or_default()),
            negative: f64::from(score.negative.unwrap_or_default()),
            neutral: f64::from(score.neutral.unwrap_or_default()),
            mixed: f64::from(score.mixed.unwrap_or_default()),
        }),
    }))
}

/// The Amazon Comprehend client the analysis is asked for through.
///
/// The transport is this emulator's own, in process, so the analysis is served
/// by the Amazon Comprehend this emulator mounts and no connection is opened;
/// the credentials are the ones the callback hands over, which sign this call
/// and are never reported or logged. The Region only selects the endpoint the
/// client is configured for — the transport serves it in process whatever that
/// label says — and is the one THIS request was signed for, since that is the
/// Region the turn is being served in.
fn comprehend_client(
    ctx: &smithy_server_runtime::OperationContext<'_>,
) -> ::aws_sdk_comprehend::Client {
    let region = ::emulator_server::sigv4_credential_scope(&ctx.parts().headers)
        .map(|scope| scope.region)
        .unwrap_or_else(|| lexmodels::state::DEFAULT_REGION.to_string());
    let config = ::aws_sdk_comprehend::Config::builder()
        .behavior_version(::aws_sdk_comprehend::config::BehaviorVersion::latest())
        .http_client(ctx.callback().http_client())
        .credentials_provider(ctx.callback().aws_credentials_provider())
        .region(::aws_sdk_comprehend::config::Region::new(region.clone()))
        .endpoint_url(format!("https://comprehend.{region}.amazonaws.com"))
        // The transport is in-process: there is nothing to retry, time out or
        // watch for a stalled stream, and each of those would need a sleep
        // implementation this client is not given.
        .retry_config(::aws_sdk_comprehend::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_comprehend::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_comprehend::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_comprehend::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    ::aws_sdk_comprehend::Client::from_conf(config)
}

#[cfg(test)]
mod tests {
    //! Which locale ids are analysed, over a table spanning the languages Amazon
    //! Comprehend's own `LanguageCode` enum declares and the ones it does not.
    //! The analysis itself is driven end to end against the Amazon Comprehend
    //! this emulator mounts in
    //! `core/router/tests/all/lexv2_runtime_alias_sentiment.rs`.

    use super::*;

    /// RULE: the language subtag of the locale is what the analysis is asked
    /// for, and a locale in a language Amazon Comprehend does not read is not
    /// asked about at all.
    #[test]
    fn a_locale_is_analysed_in_its_own_language() {
        // (locale id, the language code the analysis is asked for)
        let rows: [(&str, Option<&str>); 8] = [
            ("en_US", Some("en")),
            // Another region of the same language, which is the same language.
            ("en_GB", Some("en")),
            ("pt_BR", Some("pt")),
            ("ja_JP", Some("ja")),
            ("zh_CN", Some("zh")),
            // A language the `LanguageCode` enum does not declare: Amazon
            // Comprehend reads no sentiment in it.
            ("nl_NL", None),
            ("pl_PL", None),
            // A locale id that is a language alone carries that language.
            ("de", Some("de")),
        ];
        for (locale_id, expected) in rows {
            let read = comprehend_language(locale_id);
            assert_eq!(
                read.as_deref(),
                expected,
                "case {locale_id:?}: expected the analysis to be asked for \
                 {expected:?}, got {read:?}"
            );
        }
    }
}
