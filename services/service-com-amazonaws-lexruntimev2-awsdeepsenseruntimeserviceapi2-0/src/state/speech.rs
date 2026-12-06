// SPDX-License-Identifier: CC0-1.0

//! The two ends of a SPOKEN turn: the speech a request carries, and the speech a
//! response answers with.
//!
//! "Sends user input to Amazon Lex V2. You can send text or speech"
//! (`RecognizeUtterance`), so one turn has an audio side at each end and the two
//! are independent of one another — a spoken request may be answered in text, and
//! a typed request in speech:
//!
//! * the REQUEST side is `requestContentType` plus the `inputStream` payload,
//!   "user input in PCM or Opus audio format or text format as described in the
//!   requestContentType parameter". What is heard in those bytes is
//!   [`recognition`]'s answer, and a turn that heard speech runs in
//!   [`INPUT_MODE_SPEECH`];
//! * the RESPONSE side is `responseContentType`: "if the value begins with
//!   `audio/`, Amazon Lex V2 returns speech in the response. Amazon Lex V2 uses
//!   Amazon Polly to generate the speech using the configuration that you
//!   specified in the responseContentType parameter". So the speech is Amazon
//!   Polly's — the messages of the turn are handed to `SynthesizeSpeech` through
//!   the in-process transport the framework hands this crate
//!   ([`smithy_server_runtime::OperationContext::callback`]), nothing is dialled
//!   and no connection is opened — and the voice is the one the BOT LOCALE was
//!   built with, "the Amazon Polly voice Amazon Lex uses for voice interaction
//!   with the user" (`DescribeBotLocale$voiceSettings`).
//!
//! A locale built with no `voiceSettings` has no voice to answer in, and a
//! spoken answer from it is refused as a request that cannot be served
//! ([`SPEECH_WITHOUT_VOICE_MESSAGE`]) — before the turn is taken, so no code hook
//! runs for a request that is not answered.
//!
//! Every operation that takes a `responseContentType` reads these rules here, so
//! a value one of them serves is served the same way by all of them.

pub mod recognition;

use ::aws_smithy_types::byte_stream::ByteStream;
use service_com_amazonaws_lexmodelsv2_lexmodelbuildingservicev2 as lexmodels;

use super::bot_model::LocaleVoice;
use super::{response_format, ResponseFormat, AUDIO_PREFIX};
use crate::ops::types::Message;

/// `Speech`, the `inputMode` of a turn whose input was audio — the member
/// "indicates whether the input mode to the operation was text, speech, or from
/// a touch-tone keypad" (`RecognizeUtteranceResponse$inputMode`).
pub const INPUT_MODE_SPEECH: &str = "Speech";

/// How Amazon Lex V2 refuses a spoken answer from a bot locale that was built
/// with no `voiceSettings`: the whole sentence is fixed text, naming neither the
/// locale nor the content type asked for.
pub const SPEECH_WITHOUT_VOICE_MESSAGE: &str =
    "Invalid Request: Speech output is not supported without voice settings";

/// The locale the call addresses has no voice, and the caller asked to be
/// answered in speech.
///
/// Carried as data rather than as an error, because the error enums are
/// per-operation: more than one operation takes a `responseContentType`, and
/// each lifts this sentence into its own modelled `ValidationException`.
#[derive(Debug, Clone, Copy)]
pub struct SpeechWithoutVoice;

impl SpeechWithoutVoice {
    /// The sentence this refusal carries.
    pub fn message(self) -> String {
        SPEECH_WITHOUT_VOICE_MESSAGE.to_string()
    }
}

/// The Amazon Polly audio format `mp3`, the format "audio/mpeg" asks for and the
/// one `audio/*` "defaults to" (`RecognizeUtteranceRequest$responseContentType`).
const POLLY_FORMAT_MP3: &str = "mp3";
/// The Amazon Polly audio format `ogg_vorbis`, which `audio/ogg` asks for.
const POLLY_FORMAT_OGG_VORBIS: &str = "ogg_vorbis";
/// The Amazon Polly audio format `pcm`, which `audio/pcm` asks for.
const POLLY_FORMAT_PCM: &str = "pcm";

/// The sample rate a `pcm` response is synthesized at: "if the value is
/// `audio/pcm`, the speech returned is `audio/pcm` at 16 KHz in 16-bit,
/// little-endian format" (`RecognizeUtteranceRequest$responseContentType`).
const PCM_SAMPLE_RATE: &str = "16000";

/// A reply that is to carry SPEECH: the voice it is spoken in and the Amazon
/// Polly encoding the `responseContentType` asked for.
#[derive(Debug, Clone)]
pub struct SpokenReply {
    /// The voice the addressed bot locale was built with.
    voice: LocaleVoice,
    /// The `OutputFormat` the synthesis is asked for.
    output_format: &'static str,
    /// The `SampleRate` the synthesis is asked for, where the content type fixes
    /// one, and `None` where Amazon Polly's own default for the format stands.
    sample_rate: Option<&'static str>,
}

/// What `content_type` asks the response to carry, for a locale whose voice is
/// `voice`: `Some` for a spoken answer, `None` for a text one.
///
/// "If the value begins with `audio/`, Amazon Lex V2 returns speech in the
/// response … using the configuration that you specified in the
/// responseContentType parameter": the subtype is the encoding, so `audio/ogg` is
/// synthesized as Ogg Vorbis, `audio/pcm` as 16 KHz PCM and every other audio
/// subtype — `audio/mpeg` and the `audio/*` that "defaults to mpeg" among them —
/// as MPEG.
///
/// A locale with no voice can carry no spoken answer at all, which is
/// [`SpeechWithoutVoice`] and is the caller's to fix.
pub fn spoken_reply(
    content_type: &str,
    voice: Option<&LocaleVoice>,
) -> Result<Option<SpokenReply>, SpeechWithoutVoice> {
    if response_format(content_type) != Some(ResponseFormat::Speech) {
        return Ok(None);
    }
    let voice = voice.ok_or(SpeechWithoutVoice)?;
    let subtype = content_type
        .trim()
        .to_ascii_lowercase()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .strip_prefix(AUDIO_PREFIX)
        .unwrap_or_default()
        .to_string();
    let (output_format, sample_rate) = match subtype.as_str() {
        "ogg" => (POLLY_FORMAT_OGG_VORBIS, None),
        "pcm" => (POLLY_FORMAT_PCM, Some(PCM_SAMPLE_RATE)),
        _ => (POLLY_FORMAT_MP3, None),
    };
    Ok(Some(SpokenReply {
        voice: voice.clone(),
        output_format,
        sample_rate,
    }))
}

/// The speech of the turn could not be synthesized: Amazon Polly answered the
/// synthesis with a failure, or could not be reached at all.
///
/// A failure of the DEPENDENCY the turn reached rather than of the request — the
/// caller asked for an answer in speech and the service that speaks it did not
/// produce one — so a handler answers it with the modelled
/// `DependencyFailedException`.
#[derive(Debug, Clone)]
pub struct SpeechUnavailable {
    detail: String,
}

impl SpeechUnavailable {
    /// What to tell the caller: that the speech of the answer could not be
    /// synthesized, and what the synthesis said. The wording is this emulator's
    /// own: what Amazon Lex V2 answers when Amazon Polly fails is not a sentence
    /// this service has a recorded or documented form of.
    pub fn message(&self) -> String {
        format!(
            "The speech of the response could not be synthesized by Amazon Polly: {}",
            self.detail
        )
    }
}

/// The SPEECH of `messages`, synthesized by Amazon Polly in the locale's own
/// voice — the payload an audio response carries in `audioStream`, "the prompt or
/// statement to send to the user".
///
/// A turn with nothing to say synthesizes nothing: there is no utterance to
/// speak, so the stream is empty and Amazon Polly is not asked for one.
pub async fn synthesized(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    reply: &SpokenReply,
    messages: &[Message],
) -> Result<Vec<u8>, SpeechUnavailable> {
    let text = spoken_text(messages);
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let mut synthesis = polly_client(ctx)
        .synthesize_speech()
        .text(text)
        .output_format(::aws_sdk_polly::types::OutputFormat::from(
            reply.output_format,
        ))
        .voice_id(::aws_sdk_polly::types::VoiceId::from(
            reply.voice.voice_id.as_str(),
        ));
    if let Some(sample_rate) = reply.sample_rate {
        synthesis = synthesis.sample_rate(sample_rate);
    }
    // "Indicates the type of Amazon Polly voice that Amazon Lex should use"
    // (`VoiceSettings$engine`): the locale's own, and nothing where it names
    // none, so Amazon Polly's own default for the voice stands.
    if let Some(engine) = reply.voice.engine.as_deref() {
        synthesis = synthesis.engine(::aws_sdk_polly::types::Engine::from(engine));
    }
    let spoken = synthesis.send().await.map_err(|error| {
        use ::aws_smithy_types::error::metadata::ProvideErrorMetadata;
        SpeechUnavailable {
            detail: error
                .message()
                .map(str::to_string)
                .unwrap_or_else(|| error.code().unwrap_or("Unknown").to_string()),
        }
    })?;
    collected(spoken.audio_stream).await
}

/// The bytes of a synthesized stream, read off the one response Amazon Polly
/// answered with.
async fn collected(stream: ByteStream) -> Result<Vec<u8>, SpeechUnavailable> {
    stream
        .collect()
        .await
        .map(|bytes| bytes.into_bytes().to_vec())
        .map_err(|error| SpeechUnavailable {
            detail: error.to_string(),
        })
}

/// The WORDS a spoken answer says: the content of the messages the turn is
/// answering with, in the order they are sent, since "the messages are ordered
/// based on the order that you returned the messages" and a spoken answer says
/// them in that order.
///
/// A message with no content of its own — an `ImageResponseCard`, which carries
/// its text inside the card — contributes nothing to speak.
fn spoken_text(messages: &[Message]) -> String {
    messages
        .iter()
        .filter_map(|message| message.content.as_deref())
        .map(str::trim)
        .filter(|content| !content.is_empty())
        .collect::<Vec<&str>>()
        .join(" ")
}

/// The Amazon Polly client the synthesis is asked for through.
///
/// The transport is this emulator's own, in process, so the speech is
/// synthesized by the Amazon Polly this emulator mounts and no connection is
/// opened; the credentials are the ones the callback hands over, which sign this
/// call and are never reported or logged. The Region only selects the endpoint
/// the client is configured for — the transport serves it in process whatever
/// that label says — and is the one THIS request was signed for, since that is
/// the Region the turn is being served in.
fn polly_client(ctx: &smithy_server_runtime::OperationContext<'_>) -> ::aws_sdk_polly::Client {
    let region = ::emulator_server::sigv4_credential_scope(&ctx.parts().headers)
        .map(|scope| scope.region)
        .unwrap_or_else(|| lexmodels::state::DEFAULT_REGION.to_string());
    let config = ::aws_sdk_polly::Config::builder()
        .behavior_version(::aws_sdk_polly::config::BehaviorVersion::latest())
        .http_client(ctx.callback().http_client())
        .credentials_provider(ctx.callback().aws_credentials_provider())
        .region(::aws_sdk_polly::config::Region::new(region.clone()))
        .endpoint_url(format!("https://polly.{region}.amazonaws.com"))
        // The transport is in-process: there is nothing to retry, time out or
        // watch for a stalled stream, and each of those would need a sleep
        // implementation this client is not given.
        .retry_config(::aws_sdk_polly::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_polly::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_polly::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_polly::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    ::aws_sdk_polly::Client::from_conf(config)
}

#[cfg(test)]
mod tests {
    //! Which answer a `responseContentType` asks for, and what the words of a
    //! spoken answer are. The synthesis itself is driven end to end against the
    //! Amazon Polly this emulator mounts in the crate's `speech_turn` suite.

    use super::*;

    /// A locale built with a voice.
    fn voice() -> LocaleVoice {
        LocaleVoice {
            voice_id: "Joanna".to_string(),
            engine: None,
        }
    }

    /// What encoding one `responseContentType` asks the synthesis for: the Amazon
    /// Polly format and the sample rate, or `None` where the value asks for text.
    type SpokenEncoding = Option<(&'static str, Option<&'static str>)>;

    /// RULE: an `audio/` content type asks for speech in the encoding its
    /// subtype names, the text one asks for no speech, and a locale with no
    /// voice cannot answer in speech at all.
    #[test]
    fn the_content_type_decides_the_encoding_and_the_voice_decides_whether_it_can_be_spoken() {
        // (case, responseContentType, the Polly format and sample rate owed)
        let rows: [(&str, &str, SpokenEncoding); 8] = [
            ("the text value", "text/plain;charset=utf-8", None),
            ("the text value, spelled with a space", "text/plain; charset=utf-8", None),
            ("mpeg speech", "audio/mpeg", Some(("mp3", None))),
            ("ogg speech", "audio/ogg", Some(("ogg_vorbis", None))),
            ("pcm speech, which the member fixes at 16 KHz", "audio/pcm", Some(("pcm", Some("16000")))),
            ("the wildcard, which defaults to mpeg", "audio/*", Some(("mp3", None))),
            ("an audio value in upper case", "AUDIO/PCM", Some(("pcm", Some("16000")))),
            (
                "an audio value carrying a parameter",
                "audio/mpeg; rate=22050",
                Some(("mp3", None)),
            ),
        ];

        for (case, content_type, expected) in rows {
            let spoken = spoken_reply(content_type, Some(&voice()))
                .unwrap_or_else(|_| panic!("case {case:?}: a locale with a voice can speak"));
            let actual = spoken
                .as_ref()
                .map(|reply| (reply.output_format, reply.sample_rate));
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
            // The same value, from a locale with no voice: a spoken answer is
            // refused and a text one is not.
            let voiceless = spoken_reply(content_type, None);
            assert_eq!(
                voiceless.is_err(),
                expected.is_some(),
                "case {case:?}: a voiceless locale must refuse exactly the spoken answers, \
                 got {voiceless:?}"
            );
        }
    }

    /// RULE: the words of a spoken answer are the contents of the turn's
    /// messages, in order, and a turn with nothing to say has nothing to speak.
    #[test]
    fn the_spoken_words_are_the_messages_of_the_turn() {
        let plain = |content: &str| Message {
            content: Some(content.to_string()),
            content_type: super::super::bot_model::MESSAGE_CONTENT_TYPE_PLAIN_TEXT.to_string(),
            image_response_card: None,
        };
        // (case, the messages of the turn, the words owed)
        let rows: [(&str, Vec<Message>, &str); 4] = [
            ("nothing to say", Vec::new(), ""),
            ("one message", vec![plain("Your order is on its way")], "Your order is on its way"),
            (
                "two messages, spoken in order",
                vec![plain("Got it."), plain("What size?")],
                "Got it. What size?",
            ),
            (
                "a message carrying no content of its own",
                vec![Message {
                    content: None,
                    content_type: "ImageResponseCard".to_string(),
                    image_response_card: None,
                }],
                "",
            ),
        ];

        for (case, messages, expected) in rows {
            let actual = spoken_text(&messages);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
