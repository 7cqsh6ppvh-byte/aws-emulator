// SPDX-License-Identifier: CC0-1.0

//! The MEDIA REQUIREMENTS a read of this plane states on the archive it serves,
//! and the address a streaming session is announced at.
//!
//! Four rules, all of them properties of the archived media rather than of one
//! operation, so each is driven through every operation that reads inside a
//! fragment — the clip `GetClip` muxes and the two sessions
//! `GetHLSStreamingSessionURL` and `GetDASHStreamingSessionURL` mint:
//!
//! * the codec ids a fragment's tracks may name: "the codec ID of track 1 should
//!   be `V_MPEG/ISO/AVC` (for H.264) or `V_MPEG/ISO/HEVC` (for H.265)" and,
//!   "optionally, the codec ID of track 2 should be `A_AAC` (for AAC) or
//!   `A_MS/ACM` (for G.711)"
//!   (`smithy_query(query="doc",shape="GetHLSStreamingSessionURL")`,
//!   `smithy_query(query="doc",shape="GetClip")`), so media naming anything else
//!   on any track is refused, with every track of the fragment named in the
//!   refusal;
//! * the CONTAINER each codec is served in: an HLS session packages its media as
//!   fragmented MP4 or as MPEG TS chunks (`ContainerFormat`
//!   `FRAGMENTED_MP4 | MPEG_TS`), and the transport stream this plane writes
//!   carries the H.264 elementary stream, so H.265 media is served as fragmented
//!   MP4 — which is what an MPEG-DASH session and a clip always use — and refused
//!   as MPEG TS;
//! * the sentence a codec-private-data refusal carries, which names the FORMAT the
//!   record failed to parse as and nothing of the request;
//! * the SCHEME the announced session URL is dialled over, which has to be the one
//!   the endpoint it names actually serves, since a media player is handed that URL
//!   and dials it as it stands.

use bytes::Bytes;

use super::{
    access_units, body_json, fixture_record, seed_probe_stream, seeded, sibling_url, text_body,
    unsupported_media_type, Harness, MkvFragment, EMULATOR_ENDPOINT, ID_CLUSTER, ID_CODEC_ID,
    ID_CODEC_PRIVATE, ID_DOC_TYPE, ID_EBML, ID_INFO, ID_PIXEL_HEIGHT, ID_PIXEL_WIDTH, ID_SEGMENT,
    ID_SIMPLE_BLOCK, ID_TIMESTAMP, ID_TIMESTAMP_SCALE, ID_TRACKS, ID_TRACK_ENTRY, ID_TRACK_NUMBER,
    ID_TRACK_TYPE, ID_VIDEO, KEYFRAME_FLAG, MILLISECOND_SCALE_NANOS, REGION, T0_SECS,
    TRACK_TYPE_VIDEO, UNPARSEABLE_AVC_RECORD, UNPARSEABLE_HEVC_RECORD,
};

/// The codec id of the H.264 video a producer may ingest, as the Matroska registry
/// spells it.
const AVC_CODEC_ID: &str = "V_MPEG4/ISO/AVC";

/// The codec id of the H.265 video it may ingest instead, as `GetClip` and
/// `GetDASHStreamingSessionURL` print it.
const HEVC_CODEC_ID: &str = "V_MPEGH/ISO/HEVC";

/// The spelling `GetHLSStreamingSessionURL` prints for the same codec.
const HEVC_CODEC_ID_HLS_SPELLING: &str = "V_MPEG/ISO/HEVC";

/// `TrackType` of an audio track (Matroska), which a second track declares.
const TRACK_TYPE_AUDIO: u64 = 2;

/// The geometry the container declares for a track whose record states none of
/// its own.
const DECLARED_GEOMETRY: (u64, u64) = (96, 64);

/// The `nal_unit_type` of an HEVC coded slice of an IDR picture with leading
/// pictures (ISO/IEC 23008-2 table 7-1), which an archived H.265 frame carries.
const HEVC_IDR_PICTURE: u8 = 19;

/// The `nal_unit_type` of an HEVC video, sequence and picture parameter set, the
/// three a decoder configuration record declares.
const HEVC_VIDEO_PARAMETER_SET: u8 = 32;
/// See [`HEVC_VIDEO_PARAMETER_SET`].
const HEVC_SEQUENCE_PARAMETER_SET: u8 = 33;
/// See [`HEVC_VIDEO_PARAMETER_SET`].
const HEVC_PICTURE_PARAMETER_SET: u8 = 34;

/// One track of a fragment's header, as the tests below declare one.
#[derive(Debug, Clone)]
struct TrackSpec {
    /// Its `TrackNumber`.
    number: u64,
    /// Its `TrackType`.
    kind: u64,
    /// Its `CodecID`.
    codec_id: String,
    /// Its `CodecPrivate`, when it declares one.
    codec_private: Option<Vec<u8>>,
    /// The `PixelWidth`/`PixelHeight` the container declares for it.
    pixel_size: Option<(u64, u64)>,
}

impl TrackSpec {
    /// A video track of `codec_id`, declaring `codec_private` and the geometry
    /// above.
    fn video(number: u64, codec_id: &str, codec_private: Vec<u8>) -> Self {
        Self {
            number,
            kind: TRACK_TYPE_VIDEO,
            codec_id: codec_id.to_string(),
            codec_private: Some(codec_private),
            pixel_size: Some(DECLARED_GEOMETRY),
        }
    }

    /// An audio track of `codec_id`, declaring the two bytes of an AAC audio
    /// specific configuration a producer writes as its record.
    fn audio(number: u64, codec_id: &str) -> Self {
        Self {
            number,
            kind: TRACK_TYPE_AUDIO,
            codec_id: codec_id.to_string(),
            codec_private: Some(::std::vec![0x12, 0x10]),
            pixel_size: None,
        }
    }
}

/// One archived fragment declaring `tracks`, carrying `frames` on the FIRST of
/// them.
///
/// The document layout is the one [`MkvFragment`] writes — an `EBML` header, an
/// `Info`, the `Tracks` and one `Cluster` — written here over a LIST of tracks,
/// which is what a fragment carrying video and audio declares.
fn fragment_declaring(tracks: &[TrackSpec], frames: &[Vec<u8>]) -> Vec<u8> {
    let mut document = Vec::new();
    let mut header = Vec::new();
    super::push_ebml_element(&mut header, ID_DOC_TYPE, b"matroska");
    super::push_ebml_element(&mut document, ID_EBML, &header);

    let mut segment = Vec::new();
    let mut info = Vec::new();
    super::push_ebml_element(
        &mut info,
        ID_TIMESTAMP_SCALE,
        &super::uint_body(MILLISECOND_SCALE_NANOS),
    );
    super::push_ebml_element(&mut segment, ID_INFO, &info);

    let mut declared = Vec::new();
    for track in tracks {
        let mut entry = Vec::new();
        super::push_ebml_element(&mut entry, ID_TRACK_NUMBER, &super::uint_body(track.number));
        super::push_ebml_element(&mut entry, ID_TRACK_TYPE, &super::uint_body(track.kind));
        super::push_ebml_element(&mut entry, ID_CODEC_ID, track.codec_id.as_bytes());
        if let Some(private) = &track.codec_private {
            super::push_ebml_element(&mut entry, ID_CODEC_PRIVATE, private);
        }
        if let Some((width, height)) = track.pixel_size {
            let mut video = Vec::new();
            super::push_ebml_element(&mut video, ID_PIXEL_WIDTH, &super::uint_body(width));
            super::push_ebml_element(&mut video, ID_PIXEL_HEIGHT, &super::uint_body(height));
            super::push_ebml_element(&mut entry, ID_VIDEO, &video);
        }
        super::push_ebml_element(&mut declared, ID_TRACK_ENTRY, &entry);
    }
    super::push_ebml_element(&mut segment, ID_TRACKS, &declared);

    let on_track = tracks.first().map_or(1, |track| track.number);
    let mut cluster = Vec::new();
    super::push_ebml_element(&mut cluster, ID_TIMESTAMP, &super::uint_body(0));
    for (position, frame) in frames.iter().enumerate() {
        let offset = i16::try_from(position * 33).expect("a small frame count");
        let mut block = ::std::vec![0x80 | u8::try_from(on_track).expect("a small track number")];
        block.extend_from_slice(&offset.to_be_bytes());
        block.push(KEYFRAME_FLAG);
        block.extend_from_slice(frame);
        super::push_ebml_element(&mut cluster, ID_SIMPLE_BLOCK, &block);
    }
    super::push_ebml_element(&mut segment, ID_CLUSTER, &cluster);
    super::push_ebml_element(&mut document, ID_SEGMENT, &segment);
    document
}

/// One HEVC parameter set of `kind`: the two-byte unit header the type lives in,
/// then a payload.
fn hevc_parameter_set(kind: u8, length: usize) -> Vec<u8> {
    let mut unit = ::std::vec![kind << 1, 1];
    unit.extend(::std::iter::repeat_n(0x42, length));
    unit
}

/// An `HEVCDecoderConfigurationRecord` (ISO/IEC 14496-15 §8.3.3.1) declaring the
/// three parameter sets of a track, with four-byte length fields framing the units
/// of a sample.
fn hevc_record() -> Vec<u8> {
    let sets = [
        (
            HEVC_VIDEO_PARAMETER_SET,
            hevc_parameter_set(HEVC_VIDEO_PARAMETER_SET, 4),
        ),
        (
            HEVC_SEQUENCE_PARAMETER_SET,
            hevc_parameter_set(HEVC_SEQUENCE_PARAMETER_SET, 6),
        ),
        (
            HEVC_PICTURE_PARAMETER_SET,
            hevc_parameter_set(HEVC_PICTURE_PARAMETER_SET, 3),
        ),
    ];
    // The configuration version, then the profile space, tier and profile, the
    // compatibility flags, the constraint flags and the level.
    let mut record = ::std::vec![1u8, 0x01];
    record.extend_from_slice(&[0x60, 0, 0, 0]);
    record.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    record.push(93);
    // The geometry and frame-rate fields, every one stated as unknown, then
    // `lengthSizeMinusOne` of three and the count of arrays.
    record.extend_from_slice(&[0xF0, 0, 0xFC, 0xFD, 0xF8, 0xF8, 0, 0]);
    record.push(0xFF);
    record.push(u8::try_from(sets.len()).expect("a small array count"));
    for (kind, unit) in &sets {
        record.push(0x80 | kind);
        record.extend_from_slice(&1u16.to_be_bytes());
        record.extend_from_slice(
            &u16::try_from(unit.len())
                .expect("a small parameter set")
                .to_be_bytes(),
        );
        record.extend_from_slice(unit);
    }
    record
}

/// The frames an archived H.265 fragment carries: coded pictures delimited by
/// start codes, as a producer that wrote the Annex B byte stream ingests them.
fn hevc_frames() -> Vec<Vec<u8>> {
    (0..2)
        .map(|index| {
            let mut frame = ::std::vec![0u8, 0, 0, 1, HEVC_IDR_PICTURE << 1, 0x01];
            frame.extend(::std::iter::repeat_n(0x30 + index, 6));
            frame
        })
        .collect()
}

/// A fragment whose one video track declares `codec_id` and the HEVC record.
fn hevc_fragment(codec_id: &str) -> Vec<u8> {
    fragment_declaring(
        &[TrackSpec::video(1, codec_id, hevc_record())],
        &hevc_frames(),
    )
}

/// The body of an `ON_DEMAND` clip request over the whole of `stream`.
fn clip_body(stream: &str) -> serde_json::Value {
    serde_json::json!({
        "StreamName": stream,
        "ClipFragmentSelector": {
            "FragmentSelectorType": "PRODUCER_TIMESTAMP",
            "TimestampRange": { "StartTimestamp": T0_SECS, "EndTimestamp": T0_SECS + 1000 },
        },
    })
}

/// The body of an `ON_DEMAND` session request over the whole of `stream`, with the
/// selector in the member `member` names and `extra` merged in.
fn session_body(stream: &str, member: &str, extra: serde_json::Value) -> serde_json::Value {
    super::with_members(
        &serde_json::json!({
            "StreamName": stream,
            "PlaybackMode": "ON_DEMAND",
            member: {
                "FragmentSelectorType": "PRODUCER_TIMESTAMP",
                "TimestampRange": { "StartTimestamp": T0_SECS, "EndTimestamp": T0_SECS + 1000 },
            },
        }),
        &extra,
    )
}

/// The code and message a refused response reports.
fn reported(response: &http::Response<Bytes>) -> (String, String) {
    let body = body_json(response);
    (
        body["__type"].as_str().unwrap_or_default().to_string(),
        body["Message"].as_str().unwrap_or_default().to_string(),
    )
}

/// RULE: a fragment's media type is read from the codec ids of ALL its tracks —
/// the video track must name one of the two documented video codecs and every
/// track beside it one of the two documented audio codecs — so media naming
/// anything else is refused `UnsupportedStreamMediaTypeException` (HTTP 400) with
/// one `(track <n>: <codec id>)` entry per track of the fragment, and media
/// naming only admitted codecs is served.
///
/// The rows differ along what the rule generalises over: which audio codec the
/// second track names, whether it is an admitted one, the number that track
/// carries, and a second track that names a VIDEO codec rather than an audio one.
/// RULE: the mux has preconditions, and each is the modelled refusal for it — a
/// track that declares no codec private data, codec private data that is not a
/// decoder configuration record, media whose codec ids the requirements do not
/// admit, and fragments whose frames cannot be read at all.
///
/// The rows differ along which precondition the archived media breaks, and along
/// which track and which fragment of the range breaks it. Moved here from the
/// suite's root file, beside the other rules about the media this plane admits.
#[tokio::test]
async fn get_clip_refuses_archived_media_it_cannot_mux() {
    // (case, the media the archive holds, the code, the message)
    let rows: Vec<(&str, Vec<Vec<u8>>, &str, String)> = vec![
        (
            "a track that declares no codec private data",
            vec![MkvFragment {
                codec_private: None,
                ..MkvFragment::of(0, 2)
            }
            .bytes()],
            "MissingCodecPrivateDataException",
            super::missing_codec_private_data(1),
        ),
        (
            "another track that declares none",
            vec![MkvFragment {
                track: 2,
                codec_private: None,
                ..MkvFragment::of(0, 2)
            }
            .bytes()],
            "MissingCodecPrivateDataException",
            super::missing_codec_private_data(2),
        ),
        (
            "codec private data of zero length",
            vec![MkvFragment {
                codec_private: Some(Vec::new()),
                ..MkvFragment::of(0, 2)
            }
            .bytes()],
            "MissingCodecPrivateDataException",
            super::missing_codec_private_data(1),
        ),
        (
            "a later fragment of the range that declares none",
            vec![
                MkvFragment::of(0, 2).bytes(),
                MkvFragment {
                    codec_private: None,
                    ..MkvFragment::of(2, 2)
                }
                .bytes(),
            ],
            "MissingCodecPrivateDataException",
            super::missing_codec_private_data(1),
        ),
        (
            "codec private data that is not a record at all",
            vec![MkvFragment {
                codec_private: Some(b"not-a-decoder-configuration-record".to_vec()),
                ..MkvFragment::of(0, 2)
            }
            .bytes()],
            "InvalidCodecPrivateDataException",
            UNPARSEABLE_AVC_RECORD.to_string(),
        ),
        (
            "a record of another configuration version",
            vec![MkvFragment {
                codec_private: Some({
                    let mut record = fixture_record();
                    record[0] = 2;
                    record
                }),
                ..MkvFragment::of(0, 2)
            }
            .bytes()],
            "InvalidCodecPrivateDataException",
            UNPARSEABLE_AVC_RECORD.to_string(),
        ),
        (
            "a record whose parameter set runs past its own bytes",
            vec![MkvFragment {
                codec_private: Some(fixture_record()[..8].to_vec()),
                ..MkvFragment::of(0, 2)
            }
            .bytes()],
            "InvalidCodecPrivateDataException",
            UNPARSEABLE_AVC_RECORD.to_string(),
        ),
        (
            "a record whose sequence parameter set states no profile",
            vec![MkvFragment {
                codec_private: Some(super::avc_record(&[0x67, 0x64], &[0x68, 0xEE, 0x3C, 0x80])),
                pixel_size: Some((320, 240)),
                ..MkvFragment::of(0, 2)
            }
            .bytes()],
            "InvalidCodecPrivateDataException",
            UNPARSEABLE_AVC_RECORD.to_string(),
        ),
        (
            "a record stating neither a readable parameter set nor a geometry",
            vec![MkvFragment {
                codec_private: Some(super::avc_record(
                    &[0x67, 0x64, 0x00, 0x1F, 0x00, 0x00],
                    &[0x68, 0xEE, 0x3C, 0x80],
                )),
                ..MkvFragment::of(0, 2)
            }
            .bytes()],
            "InvalidCodecPrivateDataException",
            UNPARSEABLE_AVC_RECORD.to_string(),
        ),
        (
            "an audio codec id",
            vec![MkvFragment {
                codec_id: "A_AAC".to_string(),
                ..MkvFragment::of(0, 2)
            }
            .bytes()],
            "UnsupportedStreamMediaTypeException",
            unsupported_media_type(&[(1, "A_AAC")]),
        ),
        (
            "a video codec id of neither codec this plane serves",
            vec![MkvFragment {
                codec_id: "V_VP9".to_string(),
                ..MkvFragment::of(0, 2)
            }
            .bytes()],
            "UnsupportedStreamMediaTypeException",
            unsupported_media_type(&[(1, "V_VP9")]),
        ),
        (
            "media that is not a Matroska document",
            vec![b"this is not a matroska document".to_vec()],
            "InvalidMediaFrameException",
            super::INVALID_MEDIA_FRAME.to_string(),
        ),
        (
            "a fragment that carries no frame",
            vec![MkvFragment {
                frames: Vec::new(),
                ..MkvFragment::of(0, 2)
            }
            .bytes()],
            "InvalidMediaFrameException",
            super::INVALID_MEDIA_FRAME.to_string(),
        ),
    ];

    let harness = seeded();
    for (index, (case, media, code, message)) in rows.into_iter().enumerate() {
        let stream = format!("refusal-probe-{index}");
        let body = super::seeded_clip_request(&harness, &stream, &media);
        let response = harness.post("/getClip", &body).await;
        assert_eq!(
            response.status().as_u16(),
            400,
            "case {case}: expected HTTP 400, got {} with body {:?}",
            response.status(),
            String::from_utf8_lossy(response.body())
        );
        let answered = reported(&response);
        assert_eq!(
            answered,
            (code.to_string(), message.clone()),
            "case {case}: expected ({code:?}, {message:?}), got {answered:?}"
        );
    }
}

#[tokio::test]
async fn an_audio_track_may_name_only_the_documented_audio_codecs() {
    // (case, the fragment's tracks, the refusal the clip answers, or `None` where
    // the clip is served)
    let rows: Vec<(&str, Vec<TrackSpec>, Option<String>)> = vec![
        (
            "video alone",
            vec![TrackSpec::video(1, AVC_CODEC_ID, fixture_record())],
            None,
        ),
        (
            "AAC audio beside it",
            vec![
                TrackSpec::video(1, AVC_CODEC_ID, fixture_record()),
                TrackSpec::audio(2, "A_AAC"),
            ],
            None,
        ),
        (
            "G.711 audio beside it",
            vec![
                TrackSpec::video(1, AVC_CODEC_ID, fixture_record()),
                TrackSpec::audio(2, "A_MS/ACM"),
            ],
            None,
        ),
        (
            "an audio codec outside the documented pair",
            vec![
                TrackSpec::video(1, AVC_CODEC_ID, fixture_record()),
                TrackSpec::audio(2, "A_OPUS"),
            ],
            Some(unsupported_media_type(&[(1, AVC_CODEC_ID), (2, "A_OPUS")])),
        ),
        (
            "another audio codec outside it, on a track of its own number",
            vec![
                TrackSpec::video(1, AVC_CODEC_ID, fixture_record()),
                TrackSpec::audio(7, "A_VORBIS"),
            ],
            Some(unsupported_media_type(&[(1, AVC_CODEC_ID), (7, "A_VORBIS")])),
        ),
        (
            "a second track naming a video codec",
            vec![
                TrackSpec::video(1, AVC_CODEC_ID, fixture_record()),
                TrackSpec::video(2, "V_VP9", fixture_record()),
            ],
            Some(unsupported_media_type(&[(1, AVC_CODEC_ID), (2, "V_VP9")])),
        ),
        (
            "audio alone, which names no video for the media to be read from",
            vec![TrackSpec::audio(1, "A_AAC")],
            Some(unsupported_media_type(&[(1, "A_AAC")])),
        ),
    ];

    let harness = seeded();
    for (index, (case, tracks, refusal)) in rows.iter().enumerate() {
        let stream = format!("audio-admission-{index}");
        let media = fragment_declaring(tracks, &access_units(0, 2));
        seed_probe_stream(&harness, &stream, &[media]);
        let response = harness.post("/getClip", &clip_body(&stream)).await;
        match refusal {
            None => assert_eq!(
                response.status().as_u16(),
                200,
                "case {case:?}: expected a clip, got {} with body {:?}",
                response.status(),
                String::from_utf8_lossy(response.body())
            ),
            Some(message) => {
                assert_eq!(
                    response.status().as_u16(),
                    400,
                    "case {case:?}: expected HTTP 400, got {}",
                    response.status()
                );
                let answered = reported(&response);
                assert_eq!(
                    answered,
                    (
                        "UnsupportedStreamMediaTypeException".to_string(),
                        message.clone()
                    ),
                    "case {case:?}: expected the media-type refusal naming every track, got \
                     {answered:?}"
                );
            }
        }

        // The classification is the media's, not the operation's: the same archive
        // answers the same way when a streaming session is minted over it.
        let session = harness
            .post(
                "/getHLSStreamingSessionURL",
                &session_body(&stream, "HLSFragmentSelector", serde_json::json!({})),
            )
            .await;
        let expected_status = match refusal {
            None => 200,
            Some(_) => 400,
        };
        assert_eq!(
            session.status().as_u16(),
            expected_status,
            "case {case:?}: expected HTTP {expected_status} from the session call, got {} with \
             body {:?}",
            session.status(),
            String::from_utf8_lossy(session.body())
        );
        if let Some(message) = refusal {
            let answered = reported(&session);
            assert_eq!(
                answered.1,
                message.clone(),
                "case {case:?}: the session refusal must carry the same sentence, got \
                 {answered:?}"
            );
        }
    }
}

/// One row of the container-and-codec table: what the row is about, the archived
/// media, the route and selector member the session is minted through, the
/// container the request names (or none), and the refusal expected (or none for a
/// minted session).
type ContainerRow = (
    &'static str,
    Vec<u8>,
    &'static str,
    &'static str,
    Option<&'static str>,
    Option<String>,
);

/// RULE: H.265 media is served in the fragmented-MP4 container — by an HLS
/// session that asked for it, by one that asked for no container at all and by an
/// MPEG-DASH session, which always uses it — and refused in the MPEG TS container
/// with the media-type refusal naming the track's codec id; H.264 media is served
/// in either.
///
/// The rows differ along what the rule generalises over: the codec the media
/// declares, which documented spelling of its codec id it uses, the container the
/// session asks for and the protocol it is minted on.
#[tokio::test]
async fn h265_media_is_served_as_fragmented_mp4_and_refused_as_mpeg_ts() {
    // (case, the archived media, the route, the selector member, the container the
    // request names, the refusal expected or `None` for a minted session)
    let rows: Vec<ContainerRow> = vec![
        (
            "H.265 as fragmented MP4",
            hevc_fragment(HEVC_CODEC_ID),
            "/getHLSStreamingSessionURL",
            "HLSFragmentSelector",
            Some("FRAGMENTED_MP4"),
            None,
        ),
        (
            "H.265 with no container named, which is the fragmented-MP4 default",
            hevc_fragment(HEVC_CODEC_ID),
            "/getHLSStreamingSessionURL",
            "HLSFragmentSelector",
            None,
            None,
        ),
        (
            "H.265 under the other documented spelling of its codec id",
            hevc_fragment(HEVC_CODEC_ID_HLS_SPELLING),
            "/getHLSStreamingSessionURL",
            "HLSFragmentSelector",
            Some("FRAGMENTED_MP4"),
            None,
        ),
        (
            "H.265 on an MPEG-DASH session, which always packages fragmented MP4",
            hevc_fragment(HEVC_CODEC_ID),
            "/getDASHStreamingSessionURL",
            "DASHFragmentSelector",
            None,
            None,
        ),
        (
            "H.265 as MPEG TS",
            hevc_fragment(HEVC_CODEC_ID),
            "/getHLSStreamingSessionURL",
            "HLSFragmentSelector",
            Some("MPEG_TS"),
            Some(unsupported_media_type(&[(1, HEVC_CODEC_ID)])),
        ),
        (
            "H.265 as MPEG TS under the other spelling",
            hevc_fragment(HEVC_CODEC_ID_HLS_SPELLING),
            "/getHLSStreamingSessionURL",
            "HLSFragmentSelector",
            Some("MPEG_TS"),
            Some(unsupported_media_type(&[(
                1,
                HEVC_CODEC_ID_HLS_SPELLING,
            )])),
        ),
        (
            "H.264 as MPEG TS, which the transport stream carries",
            MkvFragment::of(0, 2).bytes(),
            "/getHLSStreamingSessionURL",
            "HLSFragmentSelector",
            Some("MPEG_TS"),
            None,
        ),
        (
            "H.264 as fragmented MP4",
            MkvFragment::of(0, 2).bytes(),
            "/getHLSStreamingSessionURL",
            "HLSFragmentSelector",
            Some("FRAGMENTED_MP4"),
            None,
        ),
    ];

    let harness = seeded();
    for (index, (case, media, path, member, container, refusal)) in rows.iter().enumerate() {
        let stream = format!("container-codec-{index}");
        seed_probe_stream(&harness, &stream, ::std::slice::from_ref(media));
        let extra = match container {
            Some(format) => serde_json::json!({ "ContainerFormat": format }),
            None => serde_json::json!({}),
        };
        let response = harness
            .post(path, &session_body(&stream, member, extra))
            .await;
        match refusal {
            Some(message) => {
                assert_eq!(
                    response.status().as_u16(),
                    400,
                    "case {case:?}: expected HTTP 400, got {} with body {:?}",
                    response.status(),
                    String::from_utf8_lossy(response.body())
                );
                let answered = reported(&response);
                assert_eq!(
                    answered,
                    (
                        "UnsupportedStreamMediaTypeException".to_string(),
                        message.clone()
                    ),
                    "case {case:?}: expected the media-type refusal naming the track, got \
                     {answered:?}"
                );
            }
            None => {
                assert_eq!(
                    response.status().as_u16(),
                    200,
                    "case {case:?}: expected a minted session, got {} with body {:?}",
                    response.status(),
                    String::from_utf8_lossy(response.body())
                );
            }
        }
    }
}

/// RULE, from the other side of the same rule: the session minted over H.265
/// media SERVES it — the root document a player is handed lists the session's
/// media, names the track by an `hvc1` codec identifier and the geometry the
/// archive declares, and the initialization fragment it references carries the
/// track's own decoder configuration record for a player to set its decoder up
/// from.
#[tokio::test]
async fn an_h265_session_serves_the_playlist_and_the_initialization_of_its_track() {
    let harness = seeded();
    let stream = "h265-playback";
    seed_probe_stream(&harness, stream, &[hevc_fragment(HEVC_CODEC_ID)]);
    let url = super::minted_session_url(
        &harness,
        "H.265 over HLS",
        "/getHLSStreamingSessionURL",
        "HLSStreamingSessionURL",
        &session_body(
            stream,
            "HLSFragmentSelector",
            serde_json::json!({ "ContainerFormat": "FRAGMENTED_MP4" }),
        ),
    )
    .await;

    let master = harness.fetch(&url).await;
    assert_eq!(
        master.status().as_u16(),
        200,
        "case \"the master playlist\": expected HTTP 200, got {} with body {:?}",
        master.status(),
        text_body(&master)
    );
    let playlist = text_body(&master);
    assert!(
        playlist.starts_with("#EXTM3U"),
        "case \"the master playlist\": expected an HLS playlist, got {playlist:?}"
    );
    assert!(
        playlist.contains("CODECS=\"hvc1."),
        "case \"the master playlist\": expected the H.265 codec identifier, got {playlist:?}"
    );
    let resolution = format!("RESOLUTION={}x{}", DECLARED_GEOMETRY.0, DECLARED_GEOMETRY.1);
    assert!(
        playlist.contains(&resolution),
        "case \"the master playlist\": expected {resolution:?}, got {playlist:?}"
    );

    // Down to the media playlist, and from it to the initialization fragment it
    // names, exactly as a player follows them.
    let media_playlist_url = sibling_url(
        &url,
        &super::referenced_resources(&playlist)
            .first()
            .cloned()
            .unwrap_or_default(),
    );
    let media_playlist = harness.fetch(&media_playlist_url).await;
    assert_eq!(
        media_playlist.status().as_u16(),
        200,
        "case \"the media playlist\": expected HTTP 200, got {}",
        media_playlist.status()
    );
    let document = text_body(&media_playlist);
    let referenced = super::referenced_resources(&document);
    let initialization = referenced
        .iter()
        .find(|resource| resource.contains("getMP4InitFragment.mp4"))
        .cloned()
        .unwrap_or_else(|| {
            panic!("case \"the media playlist\": expected an EXT-X-MAP, got {document:?}")
        });
    let init = harness
        .fetch(&sibling_url(&media_playlist_url, &initialization))
        .await;
    assert_eq!(
        init.status().as_u16(),
        200,
        "case \"the initialization fragment\": expected HTTP 200, got {}",
        init.status()
    );
    let record = hevc_record();
    let carries = init
        .body()
        .windows(record.len())
        .any(|window| window == record.as_slice());
    assert!(
        carries,
        "case \"the initialization fragment\": expected it to carry the track's own record, got \
         {} bytes carrying none",
        init.body().len()
    );

    let fragment = referenced
        .iter()
        .find(|resource| resource.contains("getMP4MediaFragment.mp4"))
        .cloned()
        .unwrap_or_else(|| {
            panic!("case \"the media playlist\": expected a media fragment, got {document:?}")
        });
    let served = harness
        .fetch(&sibling_url(&media_playlist_url, &fragment))
        .await;
    assert_eq!(
        served.status().as_u16(),
        200,
        "case \"the media fragment\": expected HTTP 200, got {}",
        served.status()
    );
    for frame in hevc_frames() {
        // The frame as the written track frames it: its own unit, length-prefixed
        // rather than delimited by the start code the producer wrote.
        let unit = &frame[4..];
        let carried = served
            .body()
            .windows(unit.len())
            .any(|window| window == unit);
        assert!(
            carried,
            "case \"the media fragment\": expected it to carry the archived frame {unit:?}, got \
             {} bytes",
            served.body().len()
        );
    }
}

/// RULE: codec private data that does not parse as the decoder configuration
/// record of the format its track's codec id names is refused
/// `InvalidCodecPrivateDataException` (HTTP 400) with the sentence naming THAT
/// format and nothing of the request; a track declaring none at all is refused
/// `MissingCodecPrivateDataException` with the sentence naming the track it is
/// missing for.
///
/// The rows differ along what the rule generalises over: which codec the track
/// declares, how the record breaks (not a record at all, truncated, a record of
/// the other format, absent), and the track number it breaks on.
#[tokio::test]
async fn a_codec_private_data_refusal_names_the_format_it_could_not_parse() {
    // (case, the fragment's video track, the code, the message)
    let rows: Vec<(&str, TrackSpec, &str, String)> = vec![
        (
            "an H.264 track whose record is not one at all",
            TrackSpec::video(1, AVC_CODEC_ID, b"not-a-record".to_vec()),
            "InvalidCodecPrivateDataException",
            UNPARSEABLE_AVC_RECORD.to_string(),
        ),
        (
            "an H.264 track whose record is truncated",
            TrackSpec::video(1, AVC_CODEC_ID, fixture_record()[..8].to_vec()),
            "InvalidCodecPrivateDataException",
            UNPARSEABLE_AVC_RECORD.to_string(),
        ),
        (
            "an H.265 track whose record is not one at all",
            TrackSpec::video(1, HEVC_CODEC_ID, b"not-a-record".to_vec()),
            "InvalidCodecPrivateDataException",
            UNPARSEABLE_HEVC_RECORD.to_string(),
        ),
        (
            "an H.265 track carrying the record of the other format",
            TrackSpec::video(2, HEVC_CODEC_ID, fixture_record()),
            "InvalidCodecPrivateDataException",
            UNPARSEABLE_HEVC_RECORD.to_string(),
        ),
        (
            "an H.265 track whose record is truncated",
            TrackSpec::video(1, HEVC_CODEC_ID, hevc_record()[..12].to_vec()),
            "InvalidCodecPrivateDataException",
            UNPARSEABLE_HEVC_RECORD.to_string(),
        ),
        (
            "a track that declares no record at all",
            TrackSpec {
                codec_private: None,
                ..TrackSpec::video(3, AVC_CODEC_ID, fixture_record())
            },
            "MissingCodecPrivateDataException",
            super::missing_codec_private_data(3),
        ),
    ];

    let harness = seeded();
    for (index, (case, track, code, message)) in rows.iter().enumerate() {
        let stream = format!("record-refusal-{index}");
        let media = fragment_declaring(::std::slice::from_ref(track), &access_units(0, 2));
        seed_probe_stream(&harness, &stream, &[media]);
        // Every operation that reads inside a fragment answers the one sentence.
        let calls: [(&str, serde_json::Value); 3] = [
            ("/getClip", clip_body(&stream)),
            (
                "/getHLSStreamingSessionURL",
                session_body(&stream, "HLSFragmentSelector", serde_json::json!({})),
            ),
            (
                "/getDASHStreamingSessionURL",
                session_body(&stream, "DASHFragmentSelector", serde_json::json!({})),
            ),
        ];
        for (path, body) in calls {
            let response = harness.post(path, &body).await;
            assert_eq!(
                response.status().as_u16(),
                400,
                "case {case:?} on {path}: expected HTTP 400, got {} with body {:?}",
                response.status(),
                String::from_utf8_lossy(response.body())
            );
            let answered = reported(&response);
            assert_eq!(
                answered,
                ((*code).to_string(), message.clone()),
                "case {case:?} on {path}: expected ({code:?}, {message:?}), got {answered:?}"
            );
        }
    }
}

/// RULE: the session URL is announced over the scheme the endpoint it names is
/// dialled over — the one the caller reached this emulator on, which is what a
/// front end states when it re-addressed the request — and addresses the root
/// resource its own protocol documents: the HLS master playlist, and the MPEG-DASH
/// manifest `GetDASHManifest` serves.
///
/// The rows differ along what the rule generalises over: the scheme the request
/// arrived over, whether a front end stated it, and the protocol the session is
/// minted on.
#[tokio::test]
async fn a_session_url_is_announced_over_the_scheme_its_endpoint_serves() {
    // (case, the scheme the request was made over, what a front end states about
    // it, the scheme the announced URL must carry)
    let rows: [(&str, &str, Option<&str>, &str); 4] = [
        ("a request made over TLS", "https", None, "https"),
        ("a request made in the clear", "http", None, "http"),
        (
            "a front end the client dialled in the clear",
            "https",
            Some("http"),
            "http",
        ),
        (
            "a front end the client dialled over TLS",
            "https",
            Some("https"),
            "https",
        ),
    ];
    // (the route, the selector member, the output member, the resource the URL
    // must address)
    let protocols: [(&str, &str, &str, &str); 2] = [
        (
            "/getHLSStreamingSessionURL",
            "HLSFragmentSelector",
            "HLSStreamingSessionURL",
            "/hls/v1/getHLSMasterPlaylist.m3u8",
        ),
        (
            "/getDASHStreamingSessionURL",
            "DASHFragmentSelector",
            "DASHStreamingSessionURL",
            "/dash/v1/getDASHManifest.mpd",
        ),
    ];

    let harness = seeded();
    let stream = "announced-scheme";
    seed_probe_stream(&harness, stream, &[MkvFragment::of(0, 2).bytes()]);
    for (case, scheme, stated, expected) in rows {
        for (path, member, output, resource) in protocols {
            let body = session_body(stream, member, serde_json::json!({}));
            let response = reached_over(&harness, scheme, stated, path, &body).await;
            assert_eq!(
                response.status().as_u16(),
                200,
                "case {case:?} on {path}: expected HTTP 200, got {} with body {:?}",
                response.status(),
                String::from_utf8_lossy(response.body())
            );
            let url = body_json(&response)[output]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let prefix = format!("{expected}://{EMULATOR_ENDPOINT}{resource}?SessionToken=");
            assert!(
                url.starts_with(&prefix),
                "case {case:?} on {path}: expected a URL starting {prefix:?}, got {url:?}"
            );
            assert!(
                url.len() > prefix.len(),
                "case {case:?} on {path}: the URL must carry a session token, got {url:?}"
            );
        }
    }
}

/// POST `body` to `path` the way a client that reached this emulator over `scheme`
/// does, with `stated` as what a forwarding front end says about the scheme the
/// client dialled it over.
async fn reached_over(
    harness: &Harness,
    scheme: &str,
    stated: Option<&str>,
    path: &str,
    body: &serde_json::Value,
) -> http::Response<Bytes> {
    let mut request = http::Request::builder()
        .method("POST")
        .uri(format!("{scheme}://{EMULATOR_ENDPOINT}{path}"))
        .header("host", EMULATOR_ENDPOINT)
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/kinesisvideo/\
                 aws4_request, SignedHeaders=host, Signature=deadbeef"
            ),
        );
    if let Some(stated) = stated {
        request = request
            .header("x-forwarded-proto", stated)
            .header("x-forwarded-host", EMULATOR_ENDPOINT);
    }
    let request = request
        .body(Bytes::from(body.to_string()))
        .expect("a valid request");
    harness.router.dispatch(request).await
}
