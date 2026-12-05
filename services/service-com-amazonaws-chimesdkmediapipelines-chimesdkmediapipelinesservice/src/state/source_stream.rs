// SPDX-License-Identifier: CC0-1.0

//! The Kinesis Video Streams SOURCE a media insights pipeline ingests from, resolved where
//! Kinesis Video Streams holds it.
//!
//! A media insights pipeline reads audio out of the video streams the caller names
//! (`KinesisVideoStreamSourceRuntimeConfiguration$Streams` and, for the recording variant,
//! `KinesisVideoStreamRecordingSourceRuntimeConfiguration$Streams`), so a stream the account
//! does not hold is one of the "resources in the request" the operation's modelled
//! `NotFoundException` is about: the real service refuses the start rather than running a
//! pipeline that can never ingest anything. The members' modelled `@pattern` only says the
//! value is a kinesisvideo stream ARN, so the start resolves each one BEFORE any state is
//! written. This module is that one resolution, kept out of the handler so the store and the
//! hop stay separable.
//!
//! The question is put to this emulator's own Kinesis Video Streams, the way every emulated
//! service reaches another: the AWS SDK over the emulator's in-process transport, through the
//! operation callback — the ONE construction of that hop
//! ([`::service_common::kinesis_video_client`]) — which opens no socket, resolves no name and
//! reaches nothing outside this process. So the stream a client staged with `CreateStream` is
//! the stream this read resolves, and a `DeleteStream` is observable here at the next start.
//!
//! Only what that service ANSWERED establishes anything, which is the rule every cross-service
//! pre-condition in this tree follows (see [`crate::state::sink_bucket`] for the same reading
//! of an object store's answer): a stream is absent only where Kinesis Video Streams SAID it
//! holds none under that ARN. An emulator assembled with no Kinesis Video Streams to ask, and
//! an answer that could not be read, leave the question open rather than refused, because a
//! refusal has to be grounded in what the owning service said.
//!
//! Nothing here holds a store guard: the question is awaited.

use crate::ops::types::{
    KinesisVideoStreamRecordingSourceRuntimeConfiguration,
    KinesisVideoStreamSourceRuntimeConfiguration,
};

/// How many stream ARNs ONE start can have resolved, which is the ceiling on the resolutions
/// [`absent_source_stream`] makes per request: each member's `Streams` list is
/// `@length(min: 1, max: 2)`
/// (`smithy_query(query="shape",shape="KinesisVideoStreamSourceRuntimeConfiguration")` and
/// `…="KinesisVideoStreamRecordingSourceRuntimeConfiguration"`), and a start carries at most one
/// of each member, so a request names at most two plus two.
///
/// The modelled lengths are enforced before a handler runs; the cap is applied HERE as well, so
/// the walk below is bounded by this module rather than by what a request carried.
pub const MAX_NAMED_STREAMS: usize = 4;

/// Every Kinesis Video Streams ARN a start names as a media source, in the order the request
/// carried them: the source runtime configuration's streams followed by the recording source
/// runtime configuration's, at most [`MAX_NAMED_STREAMS`] of them.
///
/// Both members are optional and each carries a list of up to the two streams the model allows;
/// `RecordingStreamConfiguration$StreamArn` is itself optional, so a recording entry naming no
/// stream contributes nothing to resolve. Duplicates are kept: a request naming one stream twice
/// asks the same question twice and is answered the same way, and dropping them would make the
/// order of the answers depend on the collection used.
#[must_use]
pub fn named_stream_arns<'a>(
    source: Option<&'a KinesisVideoStreamSourceRuntimeConfiguration>,
    recording: Option<&'a KinesisVideoStreamRecordingSourceRuntimeConfiguration>,
) -> Vec<&'a str> {
    let sources = source
        .into_iter()
        .flat_map(|configuration| configuration.streams.iter())
        .map(|stream| stream.stream_arn.as_str());
    let recordings = recording
        .into_iter()
        .flat_map(|configuration| configuration.streams.iter())
        .filter_map(|stream| stream.stream_arn.as_deref());
    sources.chain(recordings).take(MAX_NAMED_STREAMS).collect()
}

/// The first ARN among the ones `source` and `recording` name that this emulator's Kinesis
/// Video Streams ANSWERED it holds no stream under.
///
/// `None` when every named stream resolves, when the request names none at all, and whenever
/// nothing was established about one (the module docs say when) — a start is refused only on
/// what the owning service said.
///
/// At most [`MAX_NAMED_STREAMS`] resolutions are made per start, whatever the request carries,
/// and they are made one after another, so the first absent stream is the last question asked.
///
/// Call it with NO state guard held — it awaits.
pub async fn absent_source_stream(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    source: Option<&KinesisVideoStreamSourceRuntimeConfiguration>,
    recording: Option<&KinesisVideoStreamRecordingSourceRuntimeConfiguration>,
) -> Option<String> {
    for stream_arn in named_stream_arns(source, recording) {
        if ::service_common::kinesis_video_client::stream_is_absent(ctx, region, stream_arn).await {
            return Some(stream_arn.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::types::{
        FragmentSelector, RecordingStreamConfiguration, StreamChannelDefinition,
        StreamConfiguration, TimestampRange,
    };

    /// A source runtime configuration naming `arns`, with the encoding and sample rate the
    /// model requires beside them.
    fn source(arns: &[&str]) -> KinesisVideoStreamSourceRuntimeConfiguration {
        KinesisVideoStreamSourceRuntimeConfiguration {
            streams: arns
                .iter()
                .map(|arn| StreamConfiguration {
                    stream_arn: (*arn).to_string(),
                    fragment_number: None,
                    stream_channel_definition: StreamChannelDefinition {
                        number_of_channels: 1,
                        channel_definitions: None,
                    },
                })
                .collect(),
            media_encoding: "pcm".to_string(),
            media_sample_rate: 8000,
        }
    }

    /// A recording source runtime configuration whose entries name `arns`, where `None` is an
    /// entry naming no stream at all.
    fn recording(arns: &[Option<&str>]) -> KinesisVideoStreamRecordingSourceRuntimeConfiguration {
        KinesisVideoStreamRecordingSourceRuntimeConfiguration {
            streams: arns
                .iter()
                .map(|arn| RecordingStreamConfiguration {
                    stream_arn: arn.map(str::to_string),
                })
                .collect(),
            fragment_selector: FragmentSelector {
                fragment_selector_type: "ProducerTimestamp".to_string(),
                timestamp_range: TimestampRange {
                    start_timestamp: ::aws_smithy_types::DateTime::from_secs(0),
                    end_timestamp: ::aws_smithy_types::DateTime::from_secs(1),
                },
            },
        }
    }

    const FIRST: &str = "arn:aws:kinesisvideo:us-west-2:000000000000:stream/first/1700000000000";
    const SECOND: &str = "arn:aws:kinesisvideo:us-west-2:000000000000:stream/second/1700000000001";

    /// One row: the two runtime configurations a start carries, and the ARNs they name.
    struct Row {
        case: &'static str,
        source: Option<KinesisVideoStreamSourceRuntimeConfiguration>,
        recording: Option<KinesisVideoStreamRecordingSourceRuntimeConfiguration>,
        named: Vec<&'static str>,
    }

    /// RULE: every stream ARN either runtime configuration names is one the start has to
    /// resolve, in request order, and an entry naming no stream contributes none.
    #[test]
    fn every_named_stream_is_one_to_resolve() {
        let rows = vec![
            Row {
                case: "neither runtime configuration",
                source: None,
                recording: None,
                named: vec![],
            },
            Row {
                case: "one source stream",
                source: Some(source(&[FIRST])),
                recording: None,
                named: vec![FIRST],
            },
            Row {
                case: "the two source streams the model's list allows",
                source: Some(source(&[FIRST, SECOND])),
                recording: None,
                named: vec![FIRST, SECOND],
            },
            Row {
                case: "one source stream named twice",
                source: Some(source(&[FIRST, FIRST])),
                recording: None,
                named: vec![FIRST, FIRST],
            },
            Row {
                case: "a recording source alone",
                source: None,
                recording: Some(recording(&[Some(SECOND)])),
                named: vec![SECOND],
            },
            Row {
                case: "a recording entry naming no stream",
                source: None,
                recording: Some(recording(&[None])),
                named: vec![],
            },
            Row {
                case: "both runtime configurations, source first",
                source: Some(source(&[FIRST])),
                recording: Some(recording(&[Some(SECOND), None])),
                named: vec![FIRST, SECOND],
            },
            Row {
                case: "both lists filled to the model's maximum",
                source: Some(source(&[FIRST, SECOND])),
                recording: Some(recording(&[Some(FIRST), Some(SECOND)])),
                named: vec![FIRST, SECOND, FIRST, SECOND],
            },
        ];
        for row in &rows {
            let case = row.case;
            let actual = named_stream_arns(row.source.as_ref(), row.recording.as_ref());
            assert_eq!(
                actual, row.named,
                "case {case:?}: expected {:?}, got {actual:?}",
                row.named
            );
            assert!(
                actual.len() <= MAX_NAMED_STREAMS,
                "case {case:?}: at most {MAX_NAMED_STREAMS} streams are resolved, got {}",
                actual.len()
            );
        }
    }

    /// RULE: however many streams a value carries, one start has at most
    /// [`MAX_NAMED_STREAMS`] of them resolved — the cap the modelled list lengths state, applied
    /// here as well, so no caller can choose how many resolutions a start makes.
    #[test]
    fn no_start_resolves_more_than_the_modelled_maximum() {
        // Longer than either modelled list, which the request walk refuses before a handler
        // runs: the cap below is what holds whatever reaches this reading.
        let overlong = source(&[FIRST, SECOND, FIRST, SECOND, FIRST, SECOND]);
        let overlong_recording = recording(&[Some(FIRST); 6]);
        let actual = named_stream_arns(Some(&overlong), Some(&overlong_recording));
        assert_eq!(
            actual.len(),
            MAX_NAMED_STREAMS,
            "expected the walk capped at {MAX_NAMED_STREAMS}, got {actual:?}"
        );
    }
}
