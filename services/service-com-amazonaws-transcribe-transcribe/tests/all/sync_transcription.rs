// SPDX-License-Identifier: CC0-1.0

//! `TranscribeAudio` — the SYNCHRONOUS transcription path — end to end over the wire,
//! over audio this emulator's own Amazon S3 holds and audio sent inline in the request.
//!
//! THE RULES THESE ROWS ASSERT:
//!
//! * The answer reports what the AUDIO declares about itself. Every member of
//!   `TranscribeAudioMetadata` is a determination — `MediaFormat` and
//!   `MediaSampleRateHertz` are "as detected by Amazon Transcribe", `NumberOfChannels`
//!   is "The number of audio channels in your media", and each of
//!   `SpeakersCount` / `NumberOfChannels` is "Present if you enabled" the member that
//!   asks for it (`smithy_query(query="shape", shape="TranscribeAudioMetadata")`) — so
//!   the figures come from the container header of the audio the service read, and a
//!   member the audio declares nothing for is absent rather than guessed.
//!
//! * The transcript holds NO words: nothing in this emulator decodes audio, so
//!   `Results` is the true result of a transcription that produced none — an empty
//!   `Transcript` and an empty `Items` list, both PRESENT so a client can walk them.
//!
//! * The AUDIO is refused with the code the model documents for the problem.
//!   `BadRequestException$Reason` is "A code that identifies why the audio in your
//!   request was rejected. Currently, `TranscribeAudio` returns this field, and only for
//!   problems with your audio. It isn't returned for other validation errors"
//!   (`smithy_query(query="doc", shape="BadRequestException", member="Reason")`), and
//!   that doc states what each code means — so a refusal about the audio carries its
//!   code and the documented sentence, and a refusal about anything else carries no
//!   `Reason` at all.
//!
//! * A request whose members contradict each other is refused before anything is read:
//!   the combinations the operation documents ("Include either `Language` or
//!   `LanguageDetectionMode` in your request, but not both", "A list with only one
//!   language returns a `BadRequestException`", "You can set `MaxSpeakerLabels` only if
//!   `ShowSpeakerLabels` is true", "Specify exactly one of `VocabularyName` or
//!   `Phrases`", and the limits content redaction documents for this path) are none of
//!   them expressible as a Smithy constraint, so no boundary validation refuses one.
//!
//! * `OutputConfiguration` is a location this service WRITES: "If you include
//!   `OutputConfiguration`, Amazon Transcribe writes the transcript to the Amazon S3
//!   location you specify instead, and the response contains only that location"
//!   (`smithy_query(query="operation", operation="TranscribeAudio")`), so the document is
//!   fetchable at the reported address through the object store itself.
//!
//! The rows differ along what those rules generalise over: how the audio reaches the
//! service (inline bytes, a stored object), which container it is in, its sample rate,
//! its channel count, its length (each published bound and one past it), which member
//! combination a request gets wrong, whether the output goes to a key or under a prefix,
//! and whether redaction was asked for and in which form.

use serde_json::{json, Value};

use crate::media_object_resolution::{
    call, emulator, given_bucket, given_object, given_object_declaring_language, s3,
};
use crate::transcription_jobs::{dispatch, Reply};

/// The bucket every object below lives in, created before anything names it.
const BUCKET: &str = "example-sync-media";

/// The bucket the rows that direct their transcript somewhere write into.
const OUTPUT_BUCKET: &str = "example-sync-output";

/// A bucket no `CreateBucket` below ever creates.
const ABSENT_BUCKET: &str = "example-sync-missing";

/// A RIFF/WAVE file of `seconds` of silence at `sample_rate` over `channels` channels.
///
/// Written with the RIFF/WAVE writer, so the `fmt ` chunk really states the rate and the
/// channel count and the `data` chunk really holds that much audio — what the rule is
/// about is the service reading those out of the media's own header.
fn wave(sample_rate: u32, channels: u16, seconds: f64) -> Vec<u8> {
    let spec = ::hound::WavSpec {
        channels,
        sample_rate,
        bits_per_sample: 16,
        sample_format: ::hound::SampleFormat::Int,
    };
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = ::hound::WavWriter::new(&mut buffer, spec).expect("a wave writer");
        let frames = (f64::from(sample_rate) * seconds).round() as u32;
        for _ in 0..frames {
            for _ in 0..channels {
                writer.write_sample(0i16).expect("a wave sample");
            }
        }
        writer.finalize().expect("the wave file is finished");
    }
    buffer.into_inner()
}

/// A FLAC stream whose `STREAMINFO` block declares `seconds` of audio at `sample_rate`
/// over one channel, and no audio frame.
///
/// FLAC states the length of the whole stream in its header as a SAMPLE COUNT, so a
/// stream of any length can be declared without writing an hour of audio — which is how
/// the row past the published ceiling is expressed. The layout is the FLAC format's own:
/// the `fLaC` marker, a last-metadata-block header for a 34-byte `STREAMINFO`, and that
/// block's packed rate / channel / bit-depth / sample-count field.
fn flac(sample_rate: u32, seconds: f64) -> Vec<u8> {
    let mut file = Vec::new();
    file.extend_from_slice(b"fLaC");
    file.extend_from_slice(&[0x80, 0x00, 0x00, 0x22]);
    file.extend_from_slice(&4096u16.to_be_bytes());
    file.extend_from_slice(&4096u16.to_be_bytes());
    file.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    let total_samples = (f64::from(sample_rate) * seconds).round() as u64;
    // The packed field: 20 bits of sample rate, 3 bits of (channels - 1) — one channel,
    // so zero — 5 bits of (bit depth - 1) and 36 bits of total samples.
    let packed = (u64::from(sample_rate) << 44) | (15u64 << 36) | total_samples;
    file.extend_from_slice(&packed.to_be_bytes());
    file.extend_from_slice(&[0u8; 16]);
    file
}

/// An AIFF file header: a container an audio reader recognises that the model's
/// `MediaFormat` does not enumerate, so audio in it is a format this service does not
/// transcribe rather than bytes it could not decode.
fn aiff() -> Vec<u8> {
    let mut file = Vec::new();
    file.extend_from_slice(b"FORM");
    file.extend_from_slice(&4u32.to_be_bytes());
    file.extend_from_slice(b"AIFF");
    file
}

/// `bytes` as the awsJson1_1 envelope carries a blob: base64, which is what
/// `SyncMedia$MediaBytes` is sent as. The codec is `aws_smithy_types::base64`, the
/// standard-alphabet one the wire serializer itself uses.
fn inline(bytes: &[u8]) -> Value {
    json!({"MediaBytes": ::aws_smithy_types::base64::encode(bytes)})
}

/// The `Media` member naming the object `key` of [`BUCKET`].
fn stored(key: &str) -> Value {
    json!({"MediaFileUri": format!("s3://{BUCKET}/{key}")})
}

/// The empty result this service answers with, both members PRESENT.
fn empty_results() -> Value {
    json!({"Transcript": "", "Items": []})
}

/// `TranscribeAudio` over `media`, with `members` beside it, through the emulator
/// `transcribe`.
async fn transcribe(
    transcribe: &smithy_server_runtime::MultiServiceRouter,
    media: Value,
    members: Value,
) -> Reply {
    let mut request = json!({"Media": media});
    let Value::Object(members) = members else {
        panic!("a row's members are a JSON object, got {members:?}");
    };
    for (member, value) in members {
        request[member] = value;
    }
    call(transcribe, "TranscribeAudio", request).await
}

/// The `Reason` an error body carries, or `None` for one carrying none — the member the
/// model documents only for problems with the audio.
fn reason(reply: &Reply) -> Option<String> {
    reply
        .body
        .get("Reason")
        .and_then(Value::as_str)
        .map(str::to_string)
}

#[tokio::test]
async fn the_answer_reports_what_the_audio_itself_declares() {
    let transcriber = emulator();
    given_object(&transcriber, BUCKET, "mono.wav", &wave(16_000, 1, 1.0)).await;
    given_object(&transcriber, BUCKET, "stereo.wav", &wave(48_000, 2, 1.0)).await;
    given_object(&transcriber, BUCKET, "declared.flac", &flac(8_000, 2.0)).await;

    /// One row: how the audio reached the service, the members beside it, and the
    /// `Metadata` the answer must report.
    type Row = (&'static str, Value, Value, Value);
    let rows: Vec<Row> = vec![
        (
            "a stored mono RIFF/WAVE file",
            stored("mono.wav"),
            json!({"Language": "en"}),
            json!({"MediaFormat": "wav", "MediaSampleRateHertz": 16_000}),
        ),
        (
            "the same audio sent inline in the request",
            inline(&wave(16_000, 1, 1.0)),
            json!({"Language": "en"}),
            json!({"MediaFormat": "wav", "MediaSampleRateHertz": 16_000}),
        ),
        (
            "a stereo file with channel identification asked for",
            stored("stereo.wav"),
            json!({"Language": "es", "ChannelIdentification": true}),
            json!({
                "MediaFormat": "wav",
                "MediaSampleRateHertz": 48_000,
                "NumberOfChannels": 2
            }),
        ),
        (
            "the same file without channel identification",
            stored("stereo.wav"),
            json!({"Language": "es"}),
            json!({"MediaFormat": "wav", "MediaSampleRateHertz": 48_000}),
        ),
        (
            "another container, and speaker partitioning asked for",
            stored("declared.flac"),
            json!({"Language": "fr", "ShowSpeakerLabels": true, "MaxSpeakerLabels": 4}),
            json!({
                "MediaFormat": "flac",
                "MediaSampleRateHertz": 8_000,
                "SpeakersCount": 0
            }),
        ),
        // The two modelled containers named by their own published magic number rather
        // than by a header reader: a WebM stream and an AMR file are transcribed, and
        // they declare no rate, channel count or length for anything to report.
        (
            "a Matroska/WebM stream sent inline",
            inline(&[0x1A, 0x45, 0xDF, 0xA3, 0x01, 0x00, 0x00, 0x00]),
            json!({"Language": "en"}),
            json!({"MediaFormat": "webm"}),
        ),
        (
            "an AMR file sent inline",
            inline(b"#!AMR\n\x3c\x00\x00"),
            json!({"Language": "en"}),
            json!({"MediaFormat": "amr"}),
        ),
        (
            "audio no object store was asked about declares nothing",
            json!({"MediaFileUri": "https://example.invalid/media/clip.mp4"}),
            json!({"Language": "it"}),
            // The address still evidences the format, as it does for a job.
            json!({"MediaFormat": "mp4"}),
        ),
    ];

    for (case, media, members, metadata) in &rows {
        let reply = transcribe(&transcriber, media.clone(), members.clone()).await;
        let body = reply.ok(case);
        let answered = &body["TranscriptResponse"];
        assert_eq!(
            answered["Metadata"], *metadata,
            "case {case:?}: expected the metadata {metadata:?}, got {:?}",
            answered["Metadata"]
        );
        assert_eq!(
            answered["Results"],
            empty_results(),
            "case {case:?}: a transcription that produced no words answers an empty \
             result with both members present, got {:?}",
            answered["Results"]
        );
        assert!(
            body["OutputConfiguration"].is_null(),
            "case {case:?}: a request that named no output location is answered in the \
             response, got {body:?}"
        );
        assert!(
            answered["RedactedResults"].is_null(),
            "case {case:?}: a request that asked for no redaction gets no redacted \
             result, got {answered:?}"
        );
    }
}

#[tokio::test]
async fn audio_the_service_cannot_transcribe_is_refused_with_its_own_reason() {
    let transcriber = emulator();
    // 0.25 s of audio: half the published floor.
    given_object(&transcriber, BUCKET, "brief.wav", &wave(8_000, 1, 0.25)).await;
    // An hour and a second of audio, as the stream's own header declares it.
    given_object(&transcriber, BUCKET, "epic.flac", &flac(8_000, 3_601.0)).await;
    given_object(&transcriber, BUCKET, "three.wav", &wave(16_000, 3, 1.0)).await;
    // An object that is not an audio container at all, and one that IS a container an
    // audio reader knows and the model does not list (AIFF).
    given_object(&transcriber, BUCKET, "opaque.bin", b"not audio at all").await;
    given_object(&transcriber, BUCKET, "interview.aiff", &aiff()).await;

    /// One row: the audio, the members beside it, and the `Reason` the refusal carries.
    type Row = (&'static str, Value, Value, &'static str);
    let rows: Vec<Row> = vec![
        (
            "audio under the published floor",
            stored("brief.wav"),
            json!({"Language": "en"}),
            "audioTooShort",
        ),
        (
            "the same audio sent inline",
            inline(&wave(8_000, 1, 0.25)),
            json!({"Language": "en"}),
            "audioTooShort",
        ),
        (
            "audio past the published ceiling",
            stored("epic.flac"),
            json!({"Language": "en"}),
            "audioTooLong",
        ),
        (
            "three channels with channel identification enabled",
            stored("three.wav"),
            json!({"Language": "en", "ChannelIdentification": true}),
            "unsupportedChannelCount",
        ),
        (
            "bytes no container signature names",
            stored("opaque.bin"),
            json!({"Language": "en"}),
            "invalidAudio",
        ),
        (
            "a container this service does not transcribe",
            stored("interview.aiff"),
            json!({"Language": "en"}),
            "unsupportedAudioFormat",
        ),
        (
            "an address the object store holds nothing at",
            json!({"MediaFileUri": format!("s3://{BUCKET}/nobody-uploaded.wav")}),
            json!({"Language": "en"}),
            "mediaDownloadFailed",
        ),
        (
            "an address naming a bucket and no object",
            json!({"MediaFileUri": format!("s3://{BUCKET}")}),
            json!({"Language": "en"}),
            "mediaDownloadFailed",
        ),
    ];

    /// What each code MEANS, verbatim from `BadRequestException$Reason`'s own
    /// documentation — the sentence a refusal carrying that code states.
    fn documented(reason: &str) -> &'static str {
        match reason {
            "audioTooLong" => "The audio is longer than the maximum duration of 1 hour.",
            "audioTooShort" => "The audio is shorter than 0.5 seconds.",
            "audioFileTooLarge" => "The audio is larger than the maximum size.",
            "unsupportedAudioFormat" => "The media format isn't supported.",
            "unsupportedChannelCount" => {
                "You enabled ChannelIdentification and the audio has more than two channels."
            }
            "mediaDownloadFailed" => {
                "Amazon Transcribe couldn't download the audio at your MediaFileUri."
            }
            _ => "Amazon Transcribe couldn't decode the audio.",
        }
    }

    for (case, media, members, expected) in &rows {
        let reply = transcribe(&transcriber, media.clone(), members.clone()).await;
        reply.refused(case, 400, "BadRequestException");
        let answered = reason(&reply);
        assert_eq!(
            answered.as_deref(),
            Some(*expected),
            "case {case:?}: expected the Reason {expected:?}, got {answered:?} in {:?}",
            reply.body
        );
        let message = reply.error_message(case);
        assert_eq!(
            message,
            documented(expected),
            "case {case:?}: expected the sentence the model documents for {expected:?}, \
             got {message:?}"
        );
    }
}

#[tokio::test]
async fn a_request_whose_members_contradict_each_other_is_refused_without_a_reason() {
    let transcriber = emulator();
    given_object(&transcriber, BUCKET, "request.wav", &wave(16_000, 1, 1.0)).await;
    let media = stored("request.wav");

    /// One row: the members beside `Media`, and the Region the call is signed for.
    type Row = (&'static str, Value, Option<&'static str>);
    let rows: Vec<Row> = vec![
        ("neither Language nor LanguageDetectionMode", json!({}), None),
        (
            "both Language and LanguageDetectionMode",
            json!({"Language": "en", "LanguageDetectionMode": "IDENTIFY_LANGUAGE"}),
            None,
        ),
        (
            "language options without identification",
            json!({"Language": "en", "LanguageOptions": ["en", "es"]}),
            None,
        ),
        (
            "a list with only one language",
            json!({"LanguageDetectionMode": "IDENTIFY_LANGUAGE", "LanguageOptions": ["en"]}),
            None,
        ),
        (
            "a list naming one language twice",
            json!({
                "LanguageDetectionMode": "IDENTIFY_LANGUAGE",
                "LanguageOptions": ["en", "es", "en"]
            }),
            None,
        ),
        (
            "speaker partitioning with no ceiling",
            json!({"Language": "en", "ShowSpeakerLabels": true}),
            None,
        ),
        (
            "a ceiling with no speaker partitioning",
            json!({"Language": "en", "MaxSpeakerLabels": 4}),
            None,
        ),
        (
            "a vocabulary entry naming neither a vocabulary nor phrases",
            json!({"Language": "en", "VocabularySettings": [{"Language": "en"}]}),
            None,
        ),
        (
            "a vocabulary entry naming both",
            json!({
                "Language": "en",
                "VocabularySettings": [{
                    "Language": "en",
                    "VocabularyName": "medical-terms",
                    "Phrases": [{"Text": "tympanic membrane"}]
                }]
            }),
            None,
        ),
        (
            "two entries beside a named language",
            json!({
                "Language": "en",
                "VocabularySettings": [
                    {"Language": "en", "Phrases": [{"Text": "aorta"}]},
                    {"Language": "es", "Phrases": [{"Text": "aorta"}]}
                ]
            }),
            None,
        ),
        (
            "entries of mixed type",
            json!({
                "LanguageDetectionMode": "IDENTIFY_LANGUAGE",
                "LanguageOptions": ["en", "es"],
                "VocabularySettings": [
                    {"Language": "en", "Phrases": [{"Text": "aorta"}]},
                    {"Language": "es", "VocabularyName": "terminos"}
                ]
            }),
            None,
        ),
        (
            "a filter entry for a language identification may not answer",
            json!({
                "LanguageDetectionMode": "IDENTIFY_LANGUAGE",
                "LanguageOptions": ["en", "es"],
                "VocabularyFilterSettings": {
                    "VocabularyFilterMethod": "mask",
                    "Filters": [{"Language": "fr", "Words": ["sacrebleu"]}]
                }
            }),
            None,
        ),
        (
            "redaction of a language it is not offered for",
            json!({
                "Language": "ja",
                "ContentRedaction": {"RedactionType": "PII", "RedactionOutput": "redacted"}
            }),
            None,
        ),
        (
            "redaction with identification restricted to nothing",
            json!({
                "LanguageDetectionMode": "IDENTIFY_LANGUAGE",
                "ContentRedaction": {"RedactionType": "PII", "RedactionOutput": "redacted"}
            }),
            None,
        ),
        (
            "redaction with identification restricted to an unoffered language",
            json!({
                "LanguageDetectionMode": "IDENTIFY_LANGUAGE",
                "LanguageOptions": ["en", "ja"],
                "ContentRedaction": {"RedactionType": "PII", "RedactionOutput": "redacted"}
            }),
            None,
        ),
        (
            "redaction in the one Region it is not offered in",
            json!({
                "Language": "en",
                "ContentRedaction": {"RedactionType": "PII", "RedactionOutput": "redacted"}
            }),
            Some("sa-east-1"),
        ),
    ];

    for (case, members, region) in &rows {
        let mut request = json!({"Media": media.clone()});
        let Value::Object(members) = members.clone() else {
            panic!("case {case:?}: a row's members are a JSON object");
        };
        for (member, value) in members {
            request[member] = value;
        }
        let reply = match region {
            Some(region) => {
                dispatch(&transcriber, "TranscribeAudio", request, Some(region)).await
            }
            None => call(&transcriber, "TranscribeAudio", request).await,
        };
        reply.refused(case, 400, "BadRequestException");
        let carried = reason(&reply);
        assert!(
            carried.is_none(),
            "case {case:?}: a refusal that is not about the audio carries no Reason, got \
             {carried:?}"
        );
        assert!(
            !reply.error_message(case).is_empty(),
            "case {case:?}: every refusal states why, got {:?}",
            reply.body
        );
    }
}

#[tokio::test]
async fn a_named_custom_vocabulary_must_be_one_this_region_can_apply() {
    let transcriber = emulator();
    given_object(&transcriber, BUCKET, "named.wav", &wave(16_000, 1, 1.0)).await;
    // A custom vocabulary built from the phrases the create listed, waited out until its
    // build has finished — the one state a job may apply one in.
    for (name, language) in [("english-terms", "en-US"), ("spanish-terms", "es-ES")] {
        call(
            &transcriber,
            "CreateVocabulary",
            json!({
                "VocabularyName": name,
                "LanguageCode": language,
                "Phrases": ["aorta"]
            }),
        )
        .await
        .ok(name);
    }
    for name in ["english-terms", "spanish-terms"] {
        let mut ready = false;
        for _ in 0..600 {
            let reply = call(
                &transcriber,
                "GetVocabulary",
                json!({"VocabularyName": name}),
            )
            .await;
            if reply.ok(name)["VocabularyState"] == json!("READY") {
                ready = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(ready, "case {name:?}: the custom vocabulary never became READY");
    }

    /// One row: the `VocabularySettings` entry, and whether the call is served.
    type Row = (&'static str, Value, bool);
    let rows: Vec<Row> = vec![
        (
            "a vocabulary of this entry's own language",
            json!([{"Language": "en", "VocabularyName": "english-terms"}]),
            true,
        ),
        (
            "a vocabulary recorded for another language",
            json!([{"Language": "en", "VocabularyName": "spanish-terms"}]),
            false,
        ),
        (
            "a vocabulary this Region holds none of",
            json!([{"Language": "en", "VocabularyName": "nothing-of-the-sort"}]),
            false,
        ),
        (
            "phrases provided inline, which name no record at all",
            json!([{"Language": "en", "Phrases": [{"Text": "aorta", "DisplayAs": "aorta"}]}]),
            true,
        ),
    ];

    for (case, settings, served) in &rows {
        let reply = transcribe(
            &transcriber,
            stored("named.wav"),
            json!({"Language": "en", "VocabularySettings": settings.clone()}),
        )
        .await;
        if *served {
            let body = reply.ok(case);
            assert_eq!(
                body["TranscriptResponse"]["Results"],
                empty_results(),
                "case {case:?}: an applied vocabulary changes nothing about the result, \
                 got {body:?}"
            );
        } else {
            reply.refused(case, 400, "BadRequestException");
            assert!(
                reason(&reply).is_none(),
                "case {case:?}: a refusal about a named record is not about the audio, \
                 got {:?}",
                reply.body
            );
        }
    }
}

#[tokio::test]
async fn the_transcript_is_written_at_the_location_the_request_names() {
    let transcriber = emulator();
    given_object(&transcriber, BUCKET, "output.wav", &wave(16_000, 1, 1.0)).await;
    given_bucket(&transcriber, OUTPUT_BUCKET).await;

    /// One row: the `OutputConfiguration` the request names, the redaction it asks for,
    /// and the keys the object store must hold afterwards — the first of which is the
    /// location the answer reports.
    type Row = (&'static str, &'static str, Value, Vec<&'static str>);
    let rows: Vec<Row> = vec![
        (
            "a key the request spelled",
            "transcripts/call.json",
            Value::Null,
            vec!["transcripts/call.json"],
        ),
        (
            "a prefix the call names a file under",
            "transcripts/",
            Value::Null,
            Vec::new(),
        ),
        (
            "both transcripts, with the unredacted one reported",
            "transcripts/both.json",
            json!({"RedactionType": "PII", "RedactionOutput": "redacted_and_unredacted"}),
            vec!["transcripts/both.json", "transcripts/redacted-both.json"],
        ),
        (
            "the redacted transcript alone",
            "transcripts/only.json",
            json!({"RedactionType": "PII", "RedactionOutput": "redacted"}),
            vec!["transcripts/redacted-only.json"],
        ),
    ];

    for (case, destination, redaction, stored_keys) in &rows {
        let mut members = json!({
            "Language": "en",
            "OutputConfiguration": {
                "OutputMediaFileUri": format!("s3://{OUTPUT_BUCKET}/{destination}")
            }
        });
        if !redaction.is_null() {
            members["ContentRedaction"] = redaction.clone();
        }
        let reply = transcribe(&transcriber, stored("output.wav"), members).await;
        let body = reply.ok(case);
        assert!(
            body["TranscriptResponse"].is_null(),
            "case {case:?}: a request that named an output location is answered with that \
             location alone, got {body:?}"
        );
        let reported = body["OutputConfiguration"]["OutputMediaFileUri"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected a reported location in {body:?}"))
            .to_string();
        let key = reported
            .strip_prefix(&format!("s3://{OUTPUT_BUCKET}/"))
            .unwrap_or_else(|| {
                panic!("case {case:?}: expected a location in the bucket the request named, got {reported:?}")
            })
            .to_string();
        if let Some(expected) = stored_keys.first() {
            assert_eq!(
                key, *expected,
                "case {case:?}: expected the location {expected:?} to be reported, got \
                 {key:?}"
            );
        } else {
            assert!(
                key.starts_with(destination) && key.ends_with(".json"),
                "case {case:?}: a prefix names a file under it with a .json extension, \
                 got {key:?}"
            );
        }
        // Every location the answer named, and the redacted file beside it, really serves
        // the document: a client follows the reported address with its own credentials.
        let mut keys: Vec<String> = stored_keys.iter().map(|key| (*key).to_string()).collect();
        if keys.is_empty() {
            keys.push(key.clone());
        }
        for key in &keys {
            let (status, served) =
                s3(&transcriber, "GET", &format!("/{OUTPUT_BUCKET}/{key}"), &[]).await;
            assert_eq!(
                status, 200,
                "case {case:?}: the document at {key:?} must be served, got HTTP {status}"
            );
            let document: Value = serde_json::from_slice(&served).unwrap_or_else(|error| {
                panic!(
                    "case {case:?}: the stored transcript is JSON ({error}): {:?}",
                    String::from_utf8_lossy(&served)
                )
            });
            assert_eq!(
                document["Metadata"],
                json!({"MediaFormat": "wav", "MediaSampleRateHertz": 16_000}),
                "case {case:?}: the stored document reports what the audio declared, got \
                 {document:?}"
            );
            assert_eq!(
                document["Results"],
                empty_results(),
                "case {case:?}: the stored document holds the same empty result, got \
                 {document:?}"
            );
        }
    }

    // A location in a bucket the object store does not hold has nowhere for the
    // transcript to go, so the call is refused rather than answered with an address
    // nothing serves.
    let refused = transcribe(
        &transcriber,
        stored("output.wav"),
        json!({
            "Language": "en",
            "OutputConfiguration": {
                "OutputMediaFileUri": format!("s3://{ABSENT_BUCKET}/call.json")
            }
        }),
    )
    .await;
    refused.refused("an output bucket nothing holds", 400, "BadRequestException");
    assert!(
        reason(&refused).is_none(),
        "case \"an output bucket nothing holds\": that refusal is not about the audio, \
         got {:?}",
        refused.body
    );
}

#[tokio::test]
async fn identification_reports_the_locale_the_stored_audio_evidences() {
    let transcriber = emulator();
    let audio = wave(16_000, 1, 1.0);
    // The two kinds of evidence a stored object carries about its own language: the
    // declaration the store holds for it, and the tag its address states.
    given_object_declaring_language(&transcriber, BUCKET, "declared.wav", &audio, "ja-JP").await;
    given_object(&transcriber, BUCKET, "interview-en-US.wav", &audio).await;
    given_object(&transcriber, BUCKET, "unlabelled.wav", &audio).await;

    /// One row: the audio, the options the request allowed, and the locale identification
    /// must answer with.
    type Row = (&'static str, Value, Value, Option<&'static str>);
    let rows: Vec<Row> = vec![
        (
            "a locale the stored object declares",
            stored("declared.wav"),
            Value::Null,
            Some("ja-JP"),
        ),
        (
            "a locale the object's address states",
            stored("interview-en-US.wav"),
            Value::Null,
            Some("en-US"),
        ),
        (
            "the same audio, restricted to the language it evidences",
            stored("interview-en-US.wav"),
            json!(["en", "es"]),
            Some("en-US"),
        ),
        (
            "the same audio, restricted to languages it does not evidence",
            stored("interview-en-US.wav"),
            json!(["es", "pt"]),
            None,
        ),
        (
            "audio that evidences no language at all",
            stored("unlabelled.wav"),
            Value::Null,
            None,
        ),
        (
            "audio sent inline, which names no stored object to read",
            inline(&audio),
            Value::Null,
            None,
        ),
    ];

    for (case, media, options, expected) in &rows {
        let mut members = json!({"LanguageDetectionMode": "IDENTIFY_LANGUAGE"});
        if !options.is_null() {
            members["LanguageOptions"] = options.clone();
        }
        let reply = transcribe(&transcriber, media.clone(), members).await;
        let body = reply.ok(case);
        let metadata = &body["TranscriptResponse"]["Metadata"];
        match expected {
            Some(code) => {
                assert_eq!(
                    metadata["LanguageCode"],
                    json!(code),
                    "case {case:?}: expected the identified locale {code:?}, got \
                     {metadata:?}"
                );
                assert_eq!(
                    metadata["LanguageCodes"],
                    json!([{"LanguageCode": code, "DurationInSeconds": 1.0}]),
                    "case {case:?}: the identified language is reported with how long the \
                     audio it was read from lasts, got {metadata:?}"
                );
            }
            None => {
                assert!(
                    metadata["LanguageCode"].is_null()
                        && metadata["LanguageCodes"].is_null(),
                    "case {case:?}: audio evidencing no language identifies none, got \
                     {metadata:?}"
                );
            }
        }
    }

    // A request that TELLS the service its language has nothing to identify, so neither
    // member is reported for it.
    let told = transcribe(
        &transcriber,
        stored("interview-en-US.wav"),
        json!({"Language": "en"}),
    )
    .await;
    let metadata = &told.ok("a request that names its own language")["TranscriptResponse"]
        ["Metadata"];
    assert!(
        metadata["LanguageCode"].is_null() && metadata["LanguageCodes"].is_null(),
        "case \"a request that names its own language\": identification reports nothing \
         for it, got {metadata:?}"
    );
}
