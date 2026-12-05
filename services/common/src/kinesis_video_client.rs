// SPDX-License-Identifier: CC0-1.0

//! The ONE construction of the in-process Kinesis Video Streams client an emulated service
//! reaches a video stream through, and the ONE question of whether that service holds the
//! stream a caller-supplied ARN names — the sibling of [`crate::kinesis_client`],
//! [`crate::firehose_client`] and [`crate::s3_client`] for the account's video streams.
//!
//! A service POINTED at a video stream — the Kinesis Video Streams source a Chime SDK media
//! insights pipeline ingests audio from today — reaches that control plane the way any
//! emulated service reaches another: the AWS SDK driven over the emulator's own in-process
//! transport, through the operation callback
//! ([`smithy_server_runtime::OperationContext::callback`]). The transport is what makes the hop
//! in-process: no socket is opened, no name is resolved, and nothing outside this process is
//! reachable from it. The endpoint URL below is addressing for that transport, not a host this
//! process connects to, and it is built from the Region alone — no part of a caller's request
//! is a destination.

use smithy_server_runtime::EmbeddedEmulator;

/// The Kinesis Video Streams client a service resolves a video stream through, addressed to
/// `region`.
///
/// The transport is in-process, so there is nothing to retry, time out or watch for a stalled
/// stream — each of those would need a sleep implementation this client is not given — and the
/// credentials the callback hands over are used directly rather than cached. Those credentials
/// are the emulator's own: the caller's `Authorization` header is never forwarded.
#[must_use]
pub fn kinesis_video_client(
    callback: &EmbeddedEmulator,
    region: &str,
) -> ::aws_sdk_kinesisvideo::Client {
    let config = ::aws_sdk_kinesisvideo::Config::builder()
        .behavior_version(::aws_sdk_kinesisvideo::config::BehaviorVersion::latest())
        .http_client(callback.http_client())
        .credentials_provider(callback.aws_credentials_provider())
        .region(::aws_sdk_kinesisvideo::config::Region::new(
            region.to_string(),
        ))
        .endpoint_url(format!("https://kinesisvideo.{region}.amazonaws.com"))
        .retry_config(::aws_sdk_kinesisvideo::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_kinesisvideo::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_kinesisvideo::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_kinesisvideo::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    ::aws_sdk_kinesisvideo::Client::from_conf(config)
}

/// Whether Kinesis Video Streams ANSWERED that `region` holds no stream under the ARN
/// `stream_arn`.
///
/// A service POINTED at a video stream it is to ingest media from has to resolve that stream
/// where Kinesis Video Streams holds it before it starts anything, or it reports work started
/// on a stream no media can ever come from. The question is put with `DescribeStream`, whose own
/// `ResourceNotFoundException` is that service saying the stream is not there.
///
/// `false` — establish nothing — for every answer that is NOT that one: an emulator assembled
/// with no Kinesis Video Streams to ask, and an answer that could not be read. A refusal has to
/// be grounded in what the owning service said, which is the rule every cross-service
/// pre-condition in this tree follows (`services/common/src/network.rs` states which resolution
/// is which).
///
/// The hop is the in-process callback into this same emulator ([`kinesis_video_client`]), so
/// nothing here opens a socket or leaves the process. Call it with NO state guard held — it
/// awaits.
pub async fn stream_is_absent(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    region: &str,
    stream_arn: &str,
) -> bool {
    match kinesis_video_client(ctx.callback(), region)
        .describe_stream()
        .stream_arn(stream_arn)
        .send()
        .await
    {
        Ok(_) => false,
        Err(error)
            if error.as_service_error().is_some_and(
                ::aws_sdk_kinesisvideo::operation::describe_stream::DescribeStreamError
                    ::is_resource_not_found_exception,
            ) =>
        {
            true
        }
        Err(error) => {
            // Not Kinesis Video Streams reporting what it holds, so this establishes nothing
            // about the stream — and it is worth a warning, because an emulator with no Kinesis
            // Video Streams mounted to ask is one where the pre-condition cannot be decided.
            // The caller's own value is rendered in its escaped `Debug` form, so an ARN
            // carrying a newline cannot forge a log line.
            ::tracing::warn!(
                stream_arn = ?stream_arn,
                detail = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "the video stream a request names could not be resolved in this emulator's \
                 Kinesis Video Streams"
            );
            false
        }
    }
}
