// SPDX-License-Identifier: CC0-1.0

//! The requirements this plane puts on the media it reads, and the modelled
//! refusals they raise.
//!
//! "An Amazon Kinesis video stream has the following requirements for providing
//! data through HLS": the media must carry H.264 or H.265 encoded video, so "the
//! codec ID of track 1 should be V_MPEG/ISO/AVC (for H.264) or V_MPEG/ISO/HEVC
//! (for H.265)" and, "optionally, the codec ID of track 2 should be A_AAC (for
//! AAC) or A_MS/ACM (for G.711)", and "the video track of each fragment must
//! contain codec private data in the Advanced Video Coding (AVC) for H.264 format
//! or HEVC for H.265 format". Three modelled errors state exactly those
//! requirements — `UnsupportedStreamMediaTypeException`,
//! `MissingCodecPrivateDataException` and `InvalidCodecPrivateDataException` —
//! and EVERY operation of this plane that has to read inside a fragment declares
//! all three: the clip `GetClip` muxes and the two streaming sessions
//! `GetHLSStreamingSessionURL` and `GetDASHStreamingSessionURL` mint.
//!
//! So the classification of archived media against those requirements, and the
//! wording each refusal carries, live HERE rather than in one of them: three
//! operations answering for one requirement out of three copies of the rule are
//! three chances to classify the same archive differently.
//!
//! The one requirement that depends on the asking operation is the CONTAINER a
//! streaming session packages its media in ([`SessionContainer`]): an HLS session
//! of MPEG TS chunks carries its video in the one elementary stream type this
//! plane writes, so H.265 media is served as fragmented MP4 — the container an
//! MPEG-DASH session and a clip always use — and refused as MPEG TS, which is the
//! media-type refusal again.

use crate::service::archived_container::{
    read_playable, ContainerFault, TrackCodec, VideoCodec,
};

/// The fixed text the refusal of media whose codec ids the requirements do not
/// admit opens with, before the tracks it names.
///
/// What follows it is one `(track <n>: <codec id>)` entry per track of the
/// fragment the media type was read from, comma separated, then a full stop — so
/// a client can tell WHICH track made the media unplayable.
const UNSUPPORTED_MEDIA_PREFIX: &str = "The type of the media is not supported or could not \
                                        be determined from the media codec ids: ";

/// The same refusal for media that declares no track at all — bytes that are not
/// a container, or a fragment whose header declares nothing — where there is no
/// codec id to name.
const UNSUPPORTED_MEDIA_WITHOUT_IDS_MESSAGE: &str = "The type of the media is not supported or \
                                                     could not be determined from the media \
                                                     codec ids.";

/// The sentence the refusal of a track that declares NO codec private data
/// carries, worded with the number of the track it is missing for — which is what
/// the recorded refusal of this class names, and the one value of the media the
/// sentence carries.
fn missing_codec_private_data_message(track: u64) -> String {
    format!("Missing codec private data in fragment for track {track}.")
}

/// Which requirement the archived media breaks.
///
/// One of the three refusals the operations of this plane model for media they
/// cannot read as the video the requirements ask for; the caller maps it onto its
/// own modelled error channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MediaRefusal {
    /// The codec ids of the fragment's tracks name no video this plane serves in
    /// the container asked for, or name a codec the requirements do not admit on
    /// a track beside the video one, so the type of the media could not be
    /// determined from them. It carries every track the fragment declared, which
    /// is what the refusal names.
    UnsupportedMediaType(Vec<TrackCodec>),
    /// The video track declares no codec private data, carrying the number of the
    /// track it is missing for.
    MissingCodecPrivateData(u64),
    /// Its codec private data does not parse as a decoder configuration record of
    /// the format its codec id names, carrying the codec it was read as.
    InvalidCodecPrivateData(VideoCodec),
}

impl MediaRefusal {
    /// The message this refusal is reported with: the sentence its error class is
    /// worded with, carrying the codec ids read from the media that broke the
    /// requirement, or the format a record failed to parse as.
    pub(crate) fn message(&self) -> String {
        match self {
            Self::UnsupportedMediaType(tracks) if tracks.is_empty() => {
                UNSUPPORTED_MEDIA_WITHOUT_IDS_MESSAGE.to_string()
            }
            Self::UnsupportedMediaType(tracks) => {
                let named: Vec<String> = tracks
                    .iter()
                    .map(|track| format!("(track {}: {})", track.number, track.codec_id))
                    .collect();
                format!("{UNSUPPORTED_MEDIA_PREFIX}{}.", named.join(", "))
            }
            Self::MissingCodecPrivateData(track) => missing_codec_private_data_message(*track),
            Self::InvalidCodecPrivateData(codec) => {
                format!("Could not parse CPD in {} format.", codec.record_format())
            }
        }
    }
}

/// What a playback session packages its media in, which is what decides whether
/// the media's own codec is one the session can serve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionContainer {
    /// Fragmented MP4 (fMP4 or CMAF): the container an MPEG-DASH session and a
    /// clip always use, and the one an HLS session uses unless it asked for the
    /// other. It carries either codec, each declared by its own record.
    FragmentedMp4,
    /// MPEG TS chunks, which an HLS session may ask for instead: the transport
    /// stream this plane writes carries the H.264 elementary stream, so H.265
    /// media has no stream type to be written as here.
    MpegTs,
}

impl SessionContainer {
    /// Whether media coded with `codec` is served in this container.
    pub(crate) fn serves(self, codec: VideoCodec) -> bool {
        match self {
            Self::FragmentedMp4 => true,
            Self::MpegTs => codec == VideoCodec::Avc,
        }
    }
}

/// The requirement `fault` breaks, or `None` when it breaks none of them — media
/// that stands in the way of the ANSWER rather than of the media type, which is
/// the asking operation's own vocabulary.
pub(crate) fn refusal(fault: &ContainerFault) -> Option<MediaRefusal> {
    match fault {
        ContainerFault::UnsupportedMedia(tracks) => {
            Some(MediaRefusal::UnsupportedMediaType(tracks.clone()))
        }
        ContainerFault::MissingCodecPrivateData(track) => {
            Some(MediaRefusal::MissingCodecPrivateData(*track))
        }
        ContainerFault::InvalidCodecPrivateData(codec) => {
            Some(MediaRefusal::InvalidCodecPrivateData(*codec))
        }
        ContainerFault::Unreadable | ContainerFault::NoFrames | ContainerFault::Unwritable(_) => {
            None
        }
    }
}

/// The requirement the media a streaming session would play breaks, or `None`
/// when a session over it can be played in `container`.
///
/// Read on the FIRST fragment the session plays, which is where the requirements
/// are determined: the media type comes "from the codec IDs of the tracks in the
/// first fragment for a playback session", and the codec private data of that
/// fragment's video track is what the session's initialization fragment carries
/// for a player to set its decoder up from.
pub(crate) fn session_media_refusal(
    media: &[u8],
    container: SessionContainer,
) -> Option<MediaRefusal> {
    match read_playable(media) {
        // Media whose container does not read at all declares no codec id either,
        // so the type of a session over it could not be determined from codec
        // ids — which is the one refusal of the three a streaming session can
        // report for media it cannot read as media.
        Err(fault) => {
            Some(refusal(&fault).unwrap_or(MediaRefusal::UnsupportedMediaType(Vec::new())))
        }
        Ok(read) => (!container.serves(read.fragment.codec))
            .then_some(MediaRefusal::UnsupportedMediaType(read.fragment.tracks)),
    }
}
