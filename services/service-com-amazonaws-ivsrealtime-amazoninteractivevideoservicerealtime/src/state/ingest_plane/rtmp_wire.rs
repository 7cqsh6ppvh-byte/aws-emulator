// SPDX-License-Identifier: CC0-1.0

//! THIS service's half of the contribution conversation: which publishes a stage ingest
//! admits, and what an admitted publish writes into this store
//! ([`super::accept_publish`] and its siblings).
//!
//! The wire itself — the handshake, the chunk stream, the AMF0 commands and the dialects real
//! encoders speak them in — is the tree's one server half of it
//! ([`::service_common::rtmp_ingest`]), served over the maintained implementation of the
//! protocol. An encoder that completes the handshake and publishes with an ingest key this
//! store holds joins that key's stage as a publishing participant; one that presents a key no
//! ingest configuration minted is refused on the wire and changes nothing.
//!
//! Containment is the core's: it owns the socket, the TLS certificate and key, the bind
//! interface, the port range, the handshake deadline, the per-connection idle timeout and the
//! connection cap. Nothing here reaches a host path, a socket or a credential — it reads what
//! the wire hands it and writes this service's own store — and it retains none of the media
//! read, so one publisher's cost to this store is the participant record its publish joined
//! and nothing per message.

use ::service_common::rtmp_ingest::{Ingest, Media, Wire};

use super::*;

/// The text beside the refusal of a publish whose key this store does not hold: what the
/// publisher got wrong, and nothing about the ingest keys this store does hold.
const PUBLISH_REFUSED_DESCRIPTION: &str =
    "The ingest key presented is not an ingest key of any ingest configuration of a stage";

/// The text beside the refusal of a PLAY request: this plane ingests contributions, and a
/// stage is subscribed to over the WHIP and events endpoints it announces beside these two.
const PLAY_REFUSED_DESCRIPTION: &str =
    "This endpoint ingests stage contributions; a stage is subscribed to over its WHIP and \
     events endpoints";

/// The `ParticipantProtocol` a publisher that dialled the ENCRYPTED half of this address
/// broadcasts with — one of the two values the modelled enum carries for an ingest protocol.
const PROTOCOL_ENCRYPTED: &str = "RTMPS";

/// The same for a publisher that dialled the address in the clear, which is what a cleartext
/// ingest configuration's publisher does
/// (`CreateIngestConfigurationRequest$insecureIngest` "allows insecure RTMP ingest").
const PROTOCOL_CLEARTEXT: &str = "RTMP";

/// What the contribution plane's publishes mean to THIS store.
pub(super) struct StageIngest {
    /// This service's store, so a publish authenticates against the ingest keys as they are
    /// NOW: a configuration deleted while a session is open is in force for the next publish.
    pub(super) state:
        ::engine::ServiceState<ComAmazonawsIvsrealtimeAmazoninteractivevideoservicerealtimeState>,
}

impl Ingest for StageIngest {
    /// One publish accepted on the contribution plane: the participant it publishes as, in
    /// the session of the stage it reached ([`AcceptedPublish`]).
    type Contribution = AcceptedPublish;

    /// Admit a publish presenting `presented` over `wire`, putting the participant the key it
    /// carries was minted for into its stage as a publisher.
    ///
    /// `presented` is the stream name as the encoder presented it, and which readings of it
    /// are an ingest key is this store's own business ([`presented_ingest_keys`]): the first
    /// reading this store holds a key for is the one the publish is admitted under.
    fn admit(&self, presented: &str, wire: Wire) -> Option<AcceptedPublish> {
        // The wire the encoder dialled is what `Participant$protocol` ("type of ingest
        // protocol that the participant employs for broadcasting") reports.
        let protocol = match wire {
            Wire::Encrypted => PROTOCOL_ENCRYPTED,
            Wire::Cleartext => PROTOCOL_CLEARTEXT,
        };
        let mut store = self.state.lock();
        let admitted = presented_ingest_keys(presented)
            .into_iter()
            .find_map(|key| accept_publish(&mut store, key, protocol));
        if let Some(accepted) = &admitted {
            ::tracing::info!(
                stage_arn = %accepted.stage_arn,
                session_id = %accepted.session_id,
                participant_id = %accepted.participant_id,
                "a publisher joined an IVS RealTime stage on the contribution plane"
            );
        }
        admitted
    }

    /// Account for one ingested message, answering whether the participant this publisher
    /// joined as is still publishing in its session.
    ///
    /// The media itself is retained nowhere: no operation of this service serves a stage's
    /// contributed media back (a stage is subscribed to over the WHIP and events endpoints a
    /// client of the real-time SDK uses), so what an accepted message means to this store is
    /// that the publisher is still there.
    ///
    /// `false` is a publisher the ingest server disconnects: `DisconnectParticipant`, a
    /// forced `DeleteIngestConfiguration` and the delete of the stage all take the participant
    /// out of the session, and a publisher left sending bytes into a stage it is no longer in
    /// is exactly what those calls mean to stop.
    fn media(&self, contribution: &AcceptedPublish, _media: Media<'_>) -> bool {
        let store = self.state.lock();
        publishing(&store, contribution)
    }

    /// Unwind the contribution, because its publisher has stopped sending: the participant
    /// leaves through the one place a participant of this service leaves, so it is reported
    /// `DISCONNECTED`, a session it emptied ends and the ingest configuration it published
    /// with reports `INACTIVE` again.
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

/// Every ingest key a publisher's stream name may be, in the order they are tried.
///
/// A broadcaster configures `rtmp(s)://<endpoint>/<streamKey>`, and what reaches an ingest
/// server as the "stream name" depends on where that encoder split the application off from
/// the key: most present the key alone, some present the whole path after the host, and some
/// append parameters of their own after it. The key itself is the one thing that
/// authenticates the publish and names the stage — `IngestConfiguration$streamKey` is the
/// "ingest-key value for the RTMP(S) protocol" — so the candidates are the readings of what
/// the publisher presented, most literal first, and the store says which of them is a key it
/// minted.
fn presented_ingest_keys(stream_key: &str) -> Vec<&str> {
    let without_query = stream_key.split('?').next().unwrap_or(stream_key);
    let mut candidates = vec![stream_key, without_query, without_query.trim_matches('/')];
    // What follows the application segment, and the last segment on its own: an encoder that
    // presented the whole path after the host.
    let trimmed = without_query.trim_matches('/');
    if let Some((_application, rest)) = trimmed.split_once('/') {
        candidates.push(rest);
    }
    if let Some(last) = trimmed.rsplit('/').next() {
        candidates.push(last);
    }
    candidates.retain(|candidate| !candidate.is_empty());
    candidates.dedup();
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the ingest key a publisher presents is read out of whatever it presented —
    /// the key alone, the key under the application path it dialed, and with or without a
    /// query the encoder appended.
    #[test]
    fn a_presented_ingest_key_is_read_out_of_what_an_encoder_presented() {
        // The rows span what the reading generalises over: the key alone, a key carrying
        // the encoder's own query, a key written with the path separator, a publisher that
        // presented the whole path after the host (an encoder that split no application off
        // the key), a key that itself carries a path separator, and nothing at all.
        let rows: &[(&str, &str, &str)] = &[
            (
                "the key alone",
                "rt_000000000000_us-east-1_abc_secret",
                "rt_000000000000_us-east-1_abc_secret",
            ),
            (
                "a key carrying a query",
                "rt_000000000000_us-east-1_abc_secret?token=1",
                "rt_000000000000_us-east-1_abc_secret",
            ),
            ("a key written with separators", "/rt_abc/", "rt_abc"),
            (
                "the whole path after the host",
                "app/rt_000000000000_us-east-1_abc_secret",
                "rt_000000000000_us-east-1_abc_secret",
            ),
            (
                "the whole path, with a query",
                "/app/rt_abc?token=1",
                "rt_abc",
            ),
            (
                "a key that itself carries a separator",
                "app/rt_abc_se/cret",
                "rt_abc_se/cret",
            ),
        ];
        for (case, presented, expected) in rows {
            let candidates = presented_ingest_keys(presented);
            assert!(
                candidates.contains(expected),
                "case {case:?}: expected {expected:?} among the keys read, got {candidates:?}"
            );
        }
        assert!(
            presented_ingest_keys("").is_empty(),
            "case no key at all: expected no key to be read, got {:?}",
            presented_ingest_keys("")
        );
    }
}
