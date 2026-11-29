// SPDX-License-Identifier: CC0-1.0

//! The warning classes a job's run RAISES, and the tally `Job$Warnings` reports them as.
//!
//! # The rule this module implements
//!
//! `Job$Warnings` is "Contains any warning messages for the job. Use to help identify
//! potential issues with your input, output, or job", a list of `WarningGroup` whose two
//! REQUIRED members are `Code` ("Warning code that identifies a specific warning in the
//! job. For more information, see
//! <https://docs.aws.amazon.com/mediaconvert/latest/ug/warning_codes.html>") and `Count`
//! ("The number of times this warning occurred in the job"). So a job reports ONE entry per
//! warning CLASS its processing raised — that class's published code, and the number of
//! occasions it was raised on — never one entry per occasion, and never a class nothing
//! raised. The codes are MediaConvert's own published catalogue, which the member's
//! documentation points at, rather than values this service chooses; this module names the
//! entries for the classes a run here can ESTABLISH, exactly as the one job error code this
//! crate reports is named from the published job error-code reference
//! ([`super::INPUT_PROBE_FAILURE_CODE`]).
//!
//! The model carries no catalogue of those codes — `Code`'s documentation points at the
//! published reference instead — so WHICH code names which class is recorded behaviour, the
//! same footing the one job error code above stands on: each constant below is the code AWS
//! reports for a job that raised that class. Nothing here keys on a particular request: the
//! CLASS is decided by the job's settings and the media the run handled, and the code is only
//! the published name of the class once it has been raised.
//!
//! A class is raised where the service COMPLETED the job and has something to report about
//! what it did: a setting it could not honour because the media does not carry what the
//! setting names, or a produced file that is missing media a consumer of it would expect —
//! the member's own documentation is "Use to help identify potential issues with your input,
//! output, or job". Each class below is established from the job's own settings together with
//! the media its run really read or wrote ([`super::JobRunRecord`]), so a job whose run
//! established none reports an empty list — the absence of a warning is itself a statement
//! about that run.

use std::collections::BTreeMap;

/// MediaConvert's published warning code for an input whose embedded timecode the service
/// could not count frames from, so it counted them from zero instead.
///
/// See the module documentation for where the codes come from: this is the published entry
/// for the timecode-source fallback [`embedded_timecode_fell_back`] establishes.
pub const EMBEDDED_TIMECODE_ABSENT_WARNING: i32 = 230_001;

/// MediaConvert's published warning code for an output produced with no audio in it.
///
/// The published entry for the silent output [`output_produced_without_audio`] establishes.
pub const OUTPUT_WITHOUT_AUDIO_WARNING: i32 = 230_005;

/// The `InputTimecodeSource` value that counts an input's frames from the timecode the media
/// itself carries (`smithy_query(query="shape",shape="InputTimecodeSource")`: `EMBEDDED`,
/// `ZEROBASED`, `SPECIFIEDSTART`).
const TIMECODE_SOURCE_EMBEDDED: &str = "EMBEDDED";

/// One warning class a run raised: the published warning code, and how many times it
/// occurred in the job (`WarningGroup$Code` and `$Count`, both required).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobWarning {
    pub code: i32,
    pub count: i32,
}

/// The warning classes one run has raised so far, each with the number of occasions it was
/// raised on.
///
/// Keyed by CODE, because `Job$Warnings` reports one group per class however many times that
/// class occurred, and ordered by it, so repeated reads of one job report its warnings in
/// the same order.
#[derive(Debug, Default, Clone)]
pub struct WarningTally {
    occurrences: BTreeMap<i32, i32>,
}

impl WarningTally {
    /// Record one occasion of the class `code` names.
    pub fn raise(&mut self, code: i32) {
        let count = self.occurrences.entry(code).or_insert(0);
        *count = count.saturating_add(1);
    }

    /// Record one occasion of `code` only when `raised` says the run established it.
    pub fn raise_if(&mut self, raised: bool, code: i32) {
        if raised {
            self.raise(code);
        }
    }

    /// What `Job$Warnings` reports: one group per class this run raised, with the number of
    /// times it occurred.
    pub fn groups(&self) -> Vec<JobWarning> {
        self.occurrences
            .iter()
            .map(|(code, count)| JobWarning {
                code: *code,
                count: *count,
            })
            .collect()
    }
}

/// Whether counting an input's frames FELL BACK from the timecode embedded in its media.
///
/// `Input$TimecodeSource` is "how the service counts input video frames... Choose Embedded
/// to use the timecodes in your input video. Choose Start at zero to start the first frame
/// at zero. Choose Specified start to start the first frame at the timecode that you specify
/// in the setting Start timecode. If you don't specify a value for Timecode source, the
/// service will use Embedded by default." So an input that asks for Embedded — by stating it
/// or by stating nothing at all — has its frames counted from the timecode its own media
/// carries, and media carrying none leaves the service counting from zero instead: that
/// fallback is this class. An input that asked to start at zero, or at a timecode it
/// specified, asked for no embedded timecode, so nothing fell back for it.
pub fn embedded_timecode_fell_back(
    timecode_source: Option<&str>,
    media_carries_embedded_timecode: bool,
) -> bool {
    !media_carries_embedded_timecode
        && timecode_source.is_none_or(|stated| {
            let stated = stated.trim();
            stated.is_empty() || stated.eq_ignore_ascii_case(TIMECODE_SOURCE_EMBEDDED)
        })
}

/// Whether an output was produced with NO AUDIO in it.
///
/// `Job$Warnings` is "Contains any warning messages for the job. Use to help identify
/// potential issues with your input, output, or job", and an output file carrying no audio
/// track at all is one of those potential issues: the media it was produced from carries no
/// audio to make one from — or none this engine could carry over — so the service wrote a
/// silent file and completed the job rather than failing it. An output that did get audio
/// raises nothing, so the class says something about the media each output was really
/// produced from.
///
/// It is the produced FILE that decides it, not what the output's `AudioDescriptions` asked
/// for: AWS raises this class for a completed transcode of media carrying no audio whose
/// outputs describe none either, so an output that asked for no audio and got none is still a
/// silent file the caller is told about.
pub fn output_produced_without_audio(produced_carries_audio: bool) -> bool {
    !produced_carries_audio
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: one group per CLASS, carrying the number of occasions that class was raised on,
    /// ordered by code — never one group per occasion.
    #[test]
    fn a_tally_reports_one_group_per_class_with_its_occurrence_count() {
        let mut tally = WarningTally::default();
        assert!(
            tally.groups().is_empty(),
            "case nothing raised: expected no group, got {:?}",
            tally.groups()
        );
        tally.raise(OUTPUT_WITHOUT_AUDIO_WARNING);
        tally.raise(EMBEDDED_TIMECODE_ABSENT_WARNING);
        tally.raise(OUTPUT_WITHOUT_AUDIO_WARNING);
        tally.raise_if(false, 999_999);
        let groups = tally.groups();
        assert_eq!(
            groups,
            vec![
                JobWarning {
                    code: EMBEDDED_TIMECODE_ABSENT_WARNING,
                    count: 1,
                },
                JobWarning {
                    code: OUTPUT_WITHOUT_AUDIO_WARNING,
                    count: 2,
                },
            ],
            "case two classes, one of them raised twice: got {groups:?}"
        );
    }

    /// RULE (`Input$TimecodeSource`): Embedded — stated or defaulted — over media carrying no
    /// embedded timecode is the fallback; any other source, or media that carries one, is not.
    #[test]
    fn the_timecode_fallback_is_embedded_asked_for_over_media_that_has_none() {
        let cases = [
            ("nothing stated, so Embedded by default", None, false, true),
            ("Embedded stated", Some("EMBEDDED"), false, true),
            ("Embedded stated in another case", Some("embedded"), false, true),
            ("Embedded with surrounding space", Some(" EMBEDDED "), false, true),
            ("a value carrying no characters", Some("   "), false, true),
            ("Embedded over media that carries one", Some("EMBEDDED"), true, false),
            ("nothing stated over media that carries one", None, true, false),
            ("Start at zero", Some("ZEROBASED"), false, false),
            ("a specified start", Some("SPECIFIEDSTART"), false, false),
        ];
        for (case, stated, carried, expected) in cases {
            let fell_back = embedded_timecode_fell_back(stated, carried);
            assert_eq!(
                fell_back, expected,
                "case {case:?}: expected {expected}, got {fell_back}"
            );
        }
    }

    /// RULE: an output produced with no audio in it raises the silent-output class; one that
    /// got audio raises nothing.
    #[test]
    fn the_silent_output_class_is_raised_for_an_output_produced_without_audio() {
        let cases = [
            ("an output produced with no audio", false, true),
            ("an output that carries audio", true, false),
        ];
        for (case, carries_audio, expected) in cases {
            let raised = output_produced_without_audio(carries_audio);
            assert_eq!(
                raised, expected,
                "case {case:?}: expected {expected}, got {raised}"
            );
        }
    }
}
