// SPDX-License-Identifier: CC0-1.0

//! The SDP ANSWER a signaling channel answers an Alexa offer with when no master peer of
//! its own took the offer.
//!
//! `SendAlexaOfferToMaster` "sends the Alexa Session Description Protocol (SDP) offer to the
//! master peer… This API returns the SDP answer from the connected master"
//! (`smithy_query(query="doc",shape="SendAlexaOfferToMaster")`), and RECORDED behaviour shows
//! the call answering 200 WITH its `Answer` member for a channel no master peer holds the
//! socket of — corpus `simparity-wire-aws-v1`, fixture
//! `kinesis-video-signaling-alexa-offer-unenforced-payload-pattern` steps `task#4`, `task#5`
//! and `task#6`, and fixture `kinesis-video-signaling-signaling-member-length-and-enum-limits`
//! step `task#7`: every one of them is an offer sent over HTTP with nothing attached to the
//! channel's signaling socket, and every one is answered 200 carrying `Answer`. So the answer
//! is the channel's, not a connected device's, whenever no device is there to give one, and a
//! device that IS attached is still the only source of that channel's answer
//! (`crate::service::wss` routes the offer to it and the answer back) — nothing in this module
//! is reached while one holds the socket.
//!
//! # What the answer says
//!
//! An answer is not a value chosen here: RFC 3264 §6 defines it as a session description
//! built FROM the offer — "for each 'm=' line in the offer, there MUST be a corresponding
//! 'm=' line in the answer", answered in the direction the offer's own is reversed into
//! (§6.1: an offer's `sendonly` is answered `recvonly`, `recvonly` with `sendonly`, and
//! `sendrecv` and `inactive` with themselves, an absent direction meaning `sendrecv`). That
//! is the computation this module performs on the offer the caller sent, and the description
//! itself is built and marshalled by the `sdp` crate — a maintained implementation of RFC
//! 4566 — so no line of it is written by hand.
//!
//! An offer whose payload is not a readable session description (the member is relayed
//! verbatim and its content is never required to be one) leaves nothing to answer per
//! media line, so the answer carries the session level alone. Either way the answer's
//! session VERSION is the offer's position in the channel's own log, which is the field RFC
//! 4566 gives for "a version number for this session description": two offers on one
//! channel are not answered with one description.

use ::sdp::description::media::MediaDescription;
use ::sdp::description::session::SessionDescription;

/// The `type` the JSEP description envelope of an answer states.
///
/// The envelope is the `RTCSessionDescription` form every Kinesis Video Streams WebRTC
/// client reads a signaling payload as: a JSON object of a `type` and the `sdp` text.
pub const ANSWER_DESCRIPTION_TYPE: &str = "answer";

/// The `type` an OFFER's envelope states, which is the envelope this module reads.
const OFFER_DESCRIPTION_TYPE: &str = "offer";

/// The envelope member carrying the description's own type.
const DESCRIPTION_TYPE_MEMBER: &str = "type";

/// The envelope member carrying the session description text.
const DESCRIPTION_SDP_MEMBER: &str = "sdp";

/// The first line of every RFC 4566 session description: SDP has exactly one version.
const SDP_VERSION_LINE: &str = "v=0";

/// RFC 3264 §6.1's reversal: what an answer states for each direction an offer can state.
const ANSWERED_DIRECTIONS: &[(&str, &str)] = &[
    ("sendrecv", "sendrecv"),
    ("sendonly", "recvonly"),
    ("recvonly", "sendonly"),
    ("inactive", "inactive"),
];

/// The direction a media line that states none means (RFC 4566 §6: `sendrecv` is the
/// default), and so the direction it is answered in.
const DEFAULT_DIRECTION: &str = "sendrecv";

/// The attribute pairing an answer's media line with the offer's (`a=mid`), carried through
/// so a client can match the two.
const MID_ATTRIBUTE: &str = "mid";

/// RTP and RTCP share one port, as every WebRTC endpoint negotiates.
const RTCP_MUX_ATTRIBUTE: &str = "rtcp-mux";

/// Upper bound of the modelled `@length` on the output member `Answer`
/// (`smithy_query(query="shape", shape="Answer")`: len 1..10000), which the answer reported
/// for an offer has to fit inside. Stated here once for this crate, and read from here by
/// the route that reports an answer.
pub const MAX_ANSWER_LEN: usize = 10_000;

/// How many characters one base64 quantum encodes to.
const BASE64_QUANTUM: usize = 4;

/// The `Answer` one offer is answered with: base64 of the JSEP description envelope around
/// [`answer_sdp`].
///
/// Base64 is the encoding every signaling payload is carried in (`MessagePayload` and
/// `Answer` alike), and the codec is the one the wire serializer already uses for a Smithy
/// blob, so this crate adds none of its own.
///
/// `offer_generation` is the offer's position in the channel's log; see the module docs.
#[must_use]
pub fn answer_payload(offer_payload: &str, offer_generation: u64) -> String {
    let offered = offered_description(offer_payload);
    let answered = encoded(&answer_sdp(offered.as_ref(), offer_generation));
    if answered.len() <= MAX_ANSWER_LEN {
        return answered;
    }
    // A description mirroring a very long offer can leave the member's own `@length` behind,
    // and an answer the response cannot carry is no answer at all: the session level alone
    // is what the channel then answers with, which is the same description an unreadable
    // offer is answered with.
    encoded(&answer_sdp(None, offer_generation))
}

/// The JSEP envelope around one session description, base64-encoded.
fn encoded(sdp: &str) -> String {
    let mut envelope = ::serde_json::Map::new();
    envelope.insert(
        DESCRIPTION_TYPE_MEMBER.to_string(),
        ::serde_json::Value::String(ANSWER_DESCRIPTION_TYPE.to_string()),
    );
    envelope.insert(
        DESCRIPTION_SDP_MEMBER.to_string(),
        ::serde_json::Value::String(sdp.to_string()),
    );
    ::aws_smithy_types::base64::encode(::serde_json::Value::Object(envelope).to_string())
}

/// The session description answering `offered`, as RFC 4566 text.
///
/// One media line per media line the offer carried, in the offer's own order, each naming
/// the formats that line named and the direction RFC 3264 §6.1 answers its own with. An
/// offer that is not a readable description leaves the session level alone.
fn answer_sdp(offered: Option<&SessionDescription>, offer_generation: u64) -> String {
    let mut description = SessionDescription::new_jsep_session_description(false);
    description.origin.session_version = offer_generation;
    let offered_media = offered
        .map(|offered| offered.media_descriptions.as_slice())
        .unwrap_or_default();
    for media in offered_media {
        description = description.with_media(answered_media(media));
    }
    description.marshal()
}

/// The media line answering one of the offer's.
fn answered_media(offered: &MediaDescription) -> MediaDescription {
    let mut answered = MediaDescription::new_jsep_media_description(
        offered.media_name.media.clone(),
        Vec::new(),
    );
    answered.media_name.formats = offered.media_name.formats.clone();
    if let Some(mid) = attribute_value(offered, MID_ATTRIBUTE) {
        answered = answered.with_value_attribute(MID_ATTRIBUTE.to_string(), mid);
    }
    answered
        .with_property_attribute(RTCP_MUX_ATTRIBUTE.to_string())
        .with_property_attribute(answered_direction(offered).to_string())
}

/// The direction the answer states for `offered`: RFC 3264 §6.1's reversal of the direction
/// the offer's own line states, or of the `sendrecv` a line that states none means.
fn answered_direction(offered: &MediaDescription) -> &'static str {
    for attribute in &offered.attributes {
        if let Some((_, answered)) = ANSWERED_DIRECTIONS
            .iter()
            .find(|(offered_direction, _)| *offered_direction == attribute.key.as_str())
        {
            return answered;
        }
    }
    DEFAULT_DIRECTION
}

/// The value one media line states for the attribute `key`, when it states one.
fn attribute_value(media: &MediaDescription, key: &str) -> Option<String> {
    media
        .attributes
        .iter()
        .find(|attribute| attribute.key == key)
        .and_then(|attribute| attribute.value.clone())
}

/// The session description an offer's `MessagePayload` carries, when it carries one.
///
/// The payload is base64 of either the JSEP envelope a WebRTC client sends
/// (`{"type":"offer","sdp":…}`) or the session description alone, and `None` for a payload
/// that is neither — which the member admits, because this plane relays it verbatim and
/// never requires it to be a description at all.
fn offered_description(offer_payload: &str) -> Option<SessionDescription> {
    let text = decoded(offer_payload)?;
    let sdp = match ::serde_json::from_str::<::serde_json::Value>(&text) {
        Ok(envelope) => envelope
            .get(DESCRIPTION_SDP_MEMBER)
            .and_then(::serde_json::Value::as_str)
            .filter(|_| {
                envelope
                    .get(DESCRIPTION_TYPE_MEMBER)
                    .and_then(::serde_json::Value::as_str)
                    .is_none_or(|description_type| description_type == OFFER_DESCRIPTION_TYPE)
            })
            .map(str::to_string)?,
        Err(_) => text,
    };
    if !sdp.starts_with(SDP_VERSION_LINE) {
        return None;
    }
    let mut reader = ::std::io::Cursor::new(sdp.as_bytes());
    SessionDescription::unmarshal(&mut reader).ok()
}

/// The text one base64 payload carries, or `None` when it carries no readable text.
///
/// The codec is `aws_smithy_types::base64`, the standard-alphabet decoder the wire
/// serializer already uses for every Smithy blob. That decoder requires a whole number of
/// quanta while the modelled payload admits `=` without mandating it, so a payload encoded
/// WITHOUT padding has the missing `=` supplied before decoding.
fn decoded(payload: &str) -> Option<String> {
    let padded = if payload.contains('=') {
        payload.to_string()
    } else {
        let missing = (BASE64_QUANTUM - payload.len() % BASE64_QUANTUM) % BASE64_QUANTUM;
        format!("{payload}{}", "=".repeat(missing))
    };
    let bytes = ::aws_smithy_types::base64::decode(&padded).ok()?;
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The description one answer payload carries, for a case to read.
    fn answered_description(case: &str, payload: &str) -> SessionDescription {
        let text = decoded(payload)
            .unwrap_or_else(|| panic!("case {case:?}: the answer must be base64 text"));
        let envelope: ::serde_json::Value = ::serde_json::from_str(&text)
            .unwrap_or_else(|error| panic!("case {case:?}: the envelope must be JSON ({error})"));
        assert_eq!(
            envelope
                .get(DESCRIPTION_TYPE_MEMBER)
                .and_then(::serde_json::Value::as_str),
            Some(ANSWER_DESCRIPTION_TYPE),
            "case {case:?}: the envelope must state that it is an answer, got {envelope}"
        );
        let sdp = envelope
            .get(DESCRIPTION_SDP_MEMBER)
            .and_then(::serde_json::Value::as_str)
            .unwrap_or_else(|| panic!("case {case:?}: the envelope carries no sdp: {envelope}"));
        let mut reader = ::std::io::Cursor::new(sdp.as_bytes());
        SessionDescription::unmarshal(&mut reader)
            .unwrap_or_else(|error| panic!("case {case:?}: {sdp} must parse as SDP ({error})"))
    }

    /// One row of [`every_offered_media_line_is_answered_in_the_reversed_direction`]: the
    /// case, the payload the caller sent, and the media lines the answer must carry — each
    /// with the direction it states.
    type AnsweredCase = (&'static str, String, Vec<(&'static str, &'static str)>);

    /// An offer is answered line for line, in the direction RFC 3264 §6.1 answers each with.
    ///
    /// The rows span the forms an offer arrives in (the JSEP envelope and the bare
    /// description), the media lines one carries, and every direction a line can state.
    #[test]
    fn every_offered_media_line_is_answered_in_the_reversed_direction() {
        let cases: Vec<AnsweredCase> = vec![
            (
                "a JSEP envelope offering audio and video",
                ::aws_smithy_types::base64::encode(
                    ::serde_json::json!({
                        "type": "offer",
                        "sdp": "v=0\r\no=- 1 1 IN IP4 203.0.113.1\r\ns=-\r\nt=0 0\r\n\
                                m=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:0\r\na=sendrecv\r\n\
                                m=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:1\r\na=sendonly\r\n",
                    })
                    .to_string(),
                ),
                vec![("audio", "sendrecv"), ("video", "recvonly")],
            ),
            (
                "a bare session description whose line states no direction",
                ::aws_smithy_types::base64::encode(
                    "v=0\r\no=- 2 2 IN IP4 198.51.100.7\r\ns=-\r\nt=0 0\r\n\
                     m=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:0\r\n",
                ),
                vec![("video", "sendrecv")],
            ),
            (
                "an offer that only receives",
                ::aws_smithy_types::base64::encode(
                    "v=0\r\no=- 3 3 IN IP4 198.51.100.9\r\ns=-\r\nt=0 0\r\n\
                     m=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=recvonly\r\n",
                ),
                vec![("audio", "sendonly")],
            ),
            (
                "an offer whose line is inactive",
                ::aws_smithy_types::base64::encode(
                    "v=0\r\no=- 4 4 IN IP4 198.51.100.11\r\ns=-\r\nt=0 0\r\n\
                     m=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=inactive\r\n",
                ),
                vec![("audio", "inactive")],
            ),
            (
                "a payload that is not a session description at all",
                "QQQQ".repeat(8),
                Vec::new(),
            ),
            (
                "a payload that is not even base64 text",
                "not base64 !".to_string(),
                Vec::new(),
            ),
        ];

        for (case, offer, expected) in &cases {
            let answered = answered_description(case, &answer_payload(offer, 1));
            let media: Vec<(String, Vec<String>)> = answered
                .media_descriptions
                .iter()
                .map(|media| {
                    (
                        media.media_name.media.clone(),
                        media
                            .attributes
                            .iter()
                            .map(|attribute| attribute.key.clone())
                            .collect(),
                    )
                })
                .collect();
            assert_eq!(
                media.len(),
                expected.len(),
                "case {case:?}: expected {} media line(s), got {media:?}",
                expected.len()
            );
            for (index, (expected_media, expected_direction)) in expected.iter().enumerate() {
                let (answered_media, attributes) = &media[index];
                assert_eq!(
                    answered_media, expected_media,
                    "case {case:?}: line {index} must answer the offer's own media, got \
                     {answered_media:?}"
                );
                assert!(
                    attributes.iter().any(|key| key == expected_direction),
                    "case {case:?}: line {index} must state {expected_direction:?}, got \
                     {attributes:?}"
                );
            }
        }
    }

    /// Two offers of one channel are answered with two descriptions, and every answer fits
    /// the modelled `Answer` length.
    #[test]
    fn each_offer_of_a_channel_is_answered_with_its_own_description() {
        // The rows span the payload sizes the member admits: a one-byte offer, a readable
        // description, and a payload at the member's own modelled maximum.
        let offers = [
            ::aws_smithy_types::base64::encode("x"),
            ::aws_smithy_types::base64::encode(
                "v=0\r\no=- 1 1 IN IP4 203.0.113.1\r\ns=-\r\nt=0 0\r\n\
                 m=video 9 UDP/TLS/RTP/SAVPF 96\r\na=sendrecv\r\n",
            ),
            ::aws_smithy_types::base64::encode("m=video 9 RTP/SAVPF 96\r\n".repeat(400)),
        ];
        for offer in &offers {
            let answers: Vec<String> = (1..=3).map(|generation| answer_payload(offer, generation)).collect();
            for (index, answer) in answers.iter().enumerate() {
                assert!(
                    (1..=MAX_ANSWER_LEN).contains(&answer.len()),
                    "case offer {index}: answer length {} is outside the modelled 1..{MAX_ANSWER_LEN}",
                    answer.len()
                );
                assert_ne!(
                    answer, offer,
                    "case offer {index}: an answer must never be the offer echoed back"
                );
                for (other, than) in answers.iter().enumerate() {
                    assert!(
                        index == other || answer != than,
                        "case offer {index} against offer {other}: each offer of a channel must \
                         be answered with its own description, got {answer:?} twice"
                    );
                }
            }
        }
    }

    /// An offer so long that mirroring it would leave the modelled `Answer` length behind is
    /// still answered, with the session level alone.
    #[test]
    fn an_answer_is_held_inside_the_modelled_length() {
        // The modelled `MessagePayload` maximum is 10000 characters, which decodes to 7500
        // bytes: a description filling them with media lines mirrors into an answer longer
        // than the member can carry.
        let offered = format!(
            "v=0\r\no=- 1 1 IN IP4 203.0.113.1\r\ns=-\r\nt=0 0\r\n{}",
            "m=video 9 UDP/TLS/RTP/SAVPF 96\r\na=sendrecv\r\n".repeat(160)
        );
        let payload = ::aws_smithy_types::base64::encode(&offered);
        let answer = answer_payload(&payload, 7);
        assert!(
            (1..=MAX_ANSWER_LEN).contains(&answer.len()),
            "answer length {} is outside the modelled 1..{MAX_ANSWER_LEN}",
            answer.len()
        );
        let answered = answered_description("a very long offer", &answer);
        assert_eq!(
            answered.origin.session_version, 7,
            "the answer must still carry the offer's own version, got {:?}",
            answered.origin.session_version
        );
    }
}
