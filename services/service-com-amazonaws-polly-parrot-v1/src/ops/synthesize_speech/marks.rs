// SPDX-License-Identifier: CC0-1.0

//! A speech mark: one line of the `application/x-json-stream` a `json` request carries.
//!
//! The four mark types the model declares describe the SAME utterance the audio formats
//! carry, so they all come off the timeline [`super::plan`] builds and are produced by
//! [`super::audio::speech_marks_stream`]. A mark that covers a stretch of `Text` reports
//! its byte offsets: a `sentence` and a `word` cover the text they are spoken from, and an
//! `ssml` mark covers the `<mark/>` element it was left by, which is the position in the
//! caller's own document that it annotates. A `viseme` is a point in time alone and
//! reports no offsets.

/// The engines that produce NO speech marks, so a request asking for marks on one of
/// them is refused rather than served.
///
/// Speech marks are a property of the ENGINE that speaks the text, not of the mark type
/// or of the operation that asked for them, so the set lives here once and both synthesis
/// paths read it. OBSERVED: the `generative` engine refuses every mark type (recorded
/// traces `polly-generative-engine-speech-marks-rejected` and
/// `polly.start-speech-synthesis-task-generative-speech-marks-rejected`); the model
/// declares no error for the combination at all
/// (`smithy_query(query="operation", operation="SynthesizeSpeech")`), so this is recorded
/// behaviour. An engine absent from this set produces marks, which is why asking for them
/// with it is served.
pub const ENGINES_WITHOUT_SPEECH_MARKS: &[&str] = &["generative"];

/// Why a request asking for `marks` while naming `engine` is refused, or `None` when that
/// engine produces speech marks (or when the request asked for none, which asks nothing of
/// the engine).
///
/// The sentence is Amazon Polly's own for this refusal: fixed text around the offending
/// mark type and the engine the request named, both taken from the request. The offending
/// type is the first the request listed, because the refusal reports one mark type and
/// reports it as the request spelled it.
pub fn speech_marks_unsupported_for_engine(marks: &[String], engine: &str) -> Option<String> {
    if !ENGINES_WITHOUT_SPEECH_MARKS.contains(&engine) {
        return None;
    }
    let offending = marks.first()?;
    Some(format!(
        "The selected speech mark type - {offending} - is not supported for this engine: \
         {engine}"
    ))
}

/// One speech mark, as Amazon Polly's `application/x-json-stream` carries it: one JSON
/// object per line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeechMark {
    /// Milliseconds from the start of the stream.
    pub time: u64,
    /// `"sentence"`, `"word"`, `"viseme"` or `"ssml"` — one of the values
    /// `SpeechMarkType` enumerates.
    pub mark_type: &'static str,
    /// The byte offsets in `Text` of the stretch this mark covers — the text a `sentence`
    /// or a `word` is spoken from, the `<mark/>` element an `ssml` mark was left by —
    /// and `None` for a mark that covers no stretch of the text at all.
    pub span: Option<(usize, usize)>,
    /// What the mark carries: the text a `sentence` or `word` covers, the mouth shape of
    /// a `viseme`, or the name of an `ssml` mark.
    pub value: String,
}

#[cfg(test)]
mod tests {
    use super::super::audio::speech_marks_stream;
    use super::*;
    use crate::ops::types::{ENGINE_VALUES, SPEECH_MARK_TYPE_VALUES};

    /// RULE: an engine that produces no speech marks refuses every mark type, naming the
    /// type the request asked for and the engine it named; an engine that produces them
    /// refuses none.
    #[test]
    fn an_engine_that_produces_no_marks_refuses_every_mark_type() {
        for engine in ENGINE_VALUES {
            for mark in SPEECH_MARK_TYPE_VALUES {
                let requested = [(*mark).to_string()];
                let refusal = speech_marks_unsupported_for_engine(&requested, engine);
                let case = format!("engine {engine:?} with mark {mark:?}");
                if ENGINES_WITHOUT_SPEECH_MARKS.contains(engine) {
                    assert_eq!(
                        refusal.as_deref(),
                        Some(
                            format!(
                                "The selected speech mark type - {mark} - is not supported \
                                 for this engine: {engine}"
                            )
                            .as_str()
                        ),
                        "case {case:?}: wrong refusal, got {refusal:?}"
                    );
                } else {
                    assert_eq!(
                        refusal, None,
                        "case {case:?}: this engine produces marks, got {refusal:?}"
                    );
                }
            }
            // A request that asks for no mark type asks nothing of the engine.
            assert_eq!(
                speech_marks_unsupported_for_engine(&[], engine),
                None,
                "engine {engine:?}: no mark type was asked for, so nothing is refused"
            );
        }
    }

    /// RULE: a mark that covers a stretch of the text reports its offsets, and one that
    /// is a point in time reports none.
    #[test]
    fn only_a_covering_mark_reports_offsets() {
        let marks = [
            SpeechMark {
                time: 0,
                mark_type: "word",
                span: Some((0, 5)),
                value: "Hello".to_string(),
            },
            SpeechMark {
                time: 7,
                mark_type: "viseme",
                span: None,
                value: "k".to_string(),
            },
        ];
        let stream = String::from_utf8(speech_marks_stream(&marks)).expect("the stream is UTF-8");
        let lines: Vec<&str> = stream.lines().collect();
        assert_eq!(lines.len(), 2, "one line a mark, got {lines:?}");
        let word: serde_json::Value =
            serde_json::from_str(lines[0]).expect("each line is a JSON object");
        assert_eq!(
            (word["start"].as_u64(), word["end"].as_u64()),
            (Some(0), Some(5)),
            "a word mark reports the offsets of the text it covers, got {word}"
        );
        let viseme: serde_json::Value =
            serde_json::from_str(lines[1]).expect("each line is a JSON object");
        assert!(
            viseme.get("start").is_none() && viseme.get("end").is_none(),
            "a viseme mark covers no stretch of the text, so it reports no offsets, got \
             {viseme}"
        );
        assert_eq!(
            viseme["value"].as_str(),
            Some("k"),
            "a viseme mark carries its mouth shape, got {viseme}"
        );
    }
}
