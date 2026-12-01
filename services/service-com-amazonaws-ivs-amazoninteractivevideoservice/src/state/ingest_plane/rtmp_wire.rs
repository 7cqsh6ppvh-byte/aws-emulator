// SPDX-License-Identifier: CC0-1.0

//! THIS service's half of the contribute conversation: which publishes the channel ingest
//! admits, and what an admitted publish writes into this store
//! ([`super::accept_publish`] and its siblings).
//!
//! The wire itself — the handshake, the chunk stream, the AMF0 commands and the dialects real
//! encoders speak them in — is the tree's one server half of it
//! ([`::service_common::rtmp_ingest`]), served over the maintained implementation of the
//! protocol. An encoder that completes the handshake and publishes with a stream key this
//! store holds brings that key's channel live and has its media packaged; one that presents a
//! key no channel minted is told so on the wire and changes nothing.
//!
//! Containment is the core's: it owns the socket, the TLS certificate and key, the bind
//! interface, the port range, the handshake deadline, the per-connection idle timeout and the
//! connection cap. Nothing here reaches a host path, a socket or a credential — it reads what
//! the wire hands it and writes this service's own store — and the media it packages is
//! bounded by the playlist's own window ([`super::ChannelPlaylist`]).

use ::rml_rtmp::sessions::StreamMetadata;
use ::service_common::rtmp_ingest::{Ingest, Media, Wire};

use super::*;

/// The text beside the refusal of a publish whose key this store does not hold: what the
/// publisher got wrong, and nothing about the keys this store does hold.
const PUBLISH_REFUSED_DESCRIPTION: &str =
    "The stream key presented is not a stream key of any channel";

/// The text beside the refusal of a PLAY request: this plane ingests, and a channel is played
/// back over HLS from the address its `playbackUrl` announces.
const PLAY_REFUSED_DESCRIPTION: &str =
    "This endpoint ingests contributions; a channel is played back from its playback URL";

/// What the contribute plane's publishes mean to THIS store.
pub(super) struct RtmpIngest {
    /// This service's store, so a publish authenticates against the stream keys as they are
    /// NOW: a key deleted while a session is open is in force for the next publish.
    pub(super) state: ::engine::ServiceState<ComAmazonawsIvsAmazoninteractivevideoserviceState>,
}

impl Ingest for RtmpIngest {
    /// What a publish accepted on the contribute plane is publishing ([`AcceptedPublish`]).
    type Contribution = AcceptedPublish;

    /// Admit a publish presenting `presented`, bringing the channel whose stream key it
    /// carries live.
    ///
    /// Which READING of what the encoder presented is a stream key is this store's own
    /// business ([`presented_stream_key`]). The wire the encoder dialled is not part of the
    /// question: a channel is brought live by the key, and `rtmp://` is what
    /// `insecureIngest`-style cleartext publishers dial on the same address.
    fn admit(&self, presented: &str, _wire: Wire) -> Option<AcceptedPublish> {
        let mut store = self.state.lock();
        let admitted = accept_publish(&mut store, presented_stream_key(presented));
        if let Some(accepted) = &admitted {
            ::tracing::info!(
                channel_arn = %accepted.channel_arn,
                stream_id = %accepted.stream_id,
                "a publisher brought an IVS channel live on the contribute plane"
            );
        }
        admitted
    }

    /// Record what the publisher's own metadata says it is sending, on the session that
    /// broadcast left behind and on the playlist its media is packaged into.
    fn metadata(&self, contribution: &AcceptedPublish, metadata: &StreamMetadata) {
        let metadata = published_metadata(metadata);
        let mut store = self.state.lock();
        publish_metadata(&mut store, contribution, &metadata);
    }

    /// Package one ingested message into the broadcast's playlist, answering whether that
    /// broadcast is still the channel's live one.
    fn media(&self, contribution: &AcceptedPublish, media: Media<'_>) -> bool {
        let kind = match media.kind {
            ::service_common::rtmp_ingest::MediaKind::Audio => MediaKind::Audio,
            ::service_common::rtmp_ingest::MediaKind::Video => MediaKind::Video,
        };
        let mut store = self.state.lock();
        publish_media(&mut store, contribution, kind, media.timestamp, media.payload)
    }

    /// Unwind the broadcast, because its publisher has stopped sending.
    fn ended(&self, contribution: &AcceptedPublish) {
        let mut store = self.state.lock();
        end_publish(&mut store, contribution);
    }

    fn publish_refused(&self) -> &str {
        PUBLISH_REFUSED_DESCRIPTION
    }

    fn play_refused(&self) -> &str {
        PLAY_REFUSED_DESCRIPTION
    }
}

/// The stream key a publisher presented: the LAST path segment of what it configured,
/// without any query the encoder appended to it.
///
/// A broadcaster configures `rtmps://<ingestEndpoint>/app/<streamKey>`, and what reaches an
/// ingest server as the "stream name" depends on where that encoder split the application
/// off from the key: most present the key alone, some present the whole path after the host,
/// and some append parameters of their own after it. The key is the one thing that
/// authenticates the publish and names the channel — "stream key used to authenticate an
/// RTMPS stream for ingestion" (`smithy_query(query="shape",shape="StreamKey")`) — so it is
/// read out of whatever the publisher presented rather than requiring one spelling of the
/// path.
fn presented_stream_key(stream_key: &str) -> &str {
    stream_key
        .split('?')
        .next()
        .unwrap_or(stream_key)
        .trim_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default()
}

/// What the publisher's own metadata says it is sending, in this service's vocabulary.
fn published_metadata(metadata: &StreamMetadata) -> PublishedMetadata {
    PublishedMetadata {
        video_width: metadata.video_width,
        video_height: metadata.video_height,
        video_codec_id: metadata.video_codec_id,
        video_frame_rate: metadata.video_frame_rate,
        video_bitrate_kbps: metadata.video_bitrate_kbps,
        audio_codec_id: metadata.audio_codec_id,
        audio_bitrate_kbps: metadata.audio_bitrate_kbps,
        audio_sample_rate: metadata.audio_sample_rate,
        audio_channels: metadata.audio_channels,
        encoder: metadata.encoder.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the stream key a publisher presents is the key itself, whatever an encoder
    /// appended to the path it configured or kept in front of it.
    #[test]
    fn a_presented_stream_key_is_read_without_what_an_encoder_appended() {
        // The rows span what the reading generalises over: the key alone, a key carrying
        // the encoder's own query, a key written with the path separator, a publisher that
        // presented the whole path after the host (an encoder that split no application off
        // the key), and nothing at all.
        let rows: &[(&str, &str, &str)] = &[
            ("the key alone", "sk_us-west-2_abc_def", "sk_us-west-2_abc_def"),
            (
                "a key carrying a query",
                "sk_us-west-2_abc_def?token=1",
                "sk_us-west-2_abc_def",
            ),
            ("a key written with separators", "/sk_abc/", "sk_abc"),
            (
                "the whole path after the host",
                "app/sk_us-west-2_abc_def",
                "sk_us-west-2_abc_def",
            ),
            (
                "the whole path, with a query",
                "/app/sk_abc?token=1",
                "sk_abc",
            ),
            ("no key at all", "", ""),
        ];
        for (case, presented, expected) in rows {
            let read = presented_stream_key(presented);
            assert_eq!(
                read, *expected,
                "case {case:?}: expected {expected:?}, got {read:?}"
            );
        }
    }
}
