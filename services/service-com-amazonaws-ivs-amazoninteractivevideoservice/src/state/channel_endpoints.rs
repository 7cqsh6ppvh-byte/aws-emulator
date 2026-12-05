// SPDX-License-Identifier: CC0-1.0

//! The two ADDRESSES every channel this service reports announces — the one an encoder
//! CONTRIBUTES to and the one a player FETCHES from — built here and nowhere else, so
//! every operation that projects a channel announces the same pair.
//!
//! RULE: a member this API fills with the address of a data plane announces a resolvable HOST
//! NAME of the interface this process answers that plane on — never an address literal —
//! because being RESOLVED and then DIALED is the only thing such a member is for, and the
//! client that holds it is outside this process. Whether the value also carries a PORT follows
//! from WHO supplies the port: a value the client completes itself with its protocol's own port
//! carries none, and a URL the client fetches exactly as it stands carries the port this
//! emulator is reached on. Both are read off something this process really bound:
//!
//! * a plane that speaks its OWN wire protocol — the CONTRIBUTE plane an encoder publishes to
//!   — is announced the host name of the interface the core bound this deployment's socket on
//!   ([`super::IngestPlane::authority`], read as a name through the workspace's one reading of
//!   the name this emulator may announce for an address it answers at,
//!   [`announced_host_name`]) and NO port. Streaming software and the documented publish
//!   recipe compose `rtmps://<ingestEndpoint>:443/app/<streamKey>` or
//!   `rtmp://<ingestEndpoint>:1935/...`, so a value that already carried a port would compose
//!   an authority with two of them, which no encoder, URL parser or SRT client accepts, and a
//!   client that renders the value as its ingest server or validates a certificate by hostname
//!   would have no name to use at all. Those are the ports the plane records itself as
//!   answering at on that name ([`super::ensure_ingest_plane`]), so the address the recipe
//!   composes is one this deployment serves. A deployment that could open no contribute plane
//!   announces NO contribute address, because there is no address to announce.
//! * a plane served at this emulator's own FRONT DOOR — the playback plane, which answers the
//!   HTTP a player fetches — is announced the `host[:port]` the request reached this emulator
//!   at ([`announced_authority`]), its host read as a name the same way, with the whole
//!   identity of the resource in the PATH ([`playback_path`]) and the scheme that front door
//!   answers on. A player GETs that URL verbatim, so it keeps the port the emulator is reached
//!   on — the one the playlist is really served at — while its host is a name the player can
//!   resolve and validate the certificate it is presented against.
//!
//! Neither member is modelled with a form (`Channel$ingestEndpoint`, `Channel$playbackUrl`
//! and `Srt$endpoint` are plain strings with no `@length` and no `@pattern`,
//! `smithy_query(query="shape",shape="Channel,Srt")`), and a client does not use either as
//! an opaque string: it points an encoder at `rtmps://<ingestEndpoint>:443/app/<streamKey>`,
//! appending the protocol's port itself, and it fetches a playback URL as it stands.
//!
//! What fills the form is this emulator's, because this emulator is the only thing serving
//! the channel:
//!
//! * `ingestEndpoint`, and the `srt.endpoint` that equals it, is "part of the definition
//!   of an ingest server, used when you set up streaming software" — the ACCOUNT's
//!   contribute server ([`announced_channel`] fills it from the name of the interface the
//!   plane answers on): every channel this emulator serves reports the SAME address, so a
//!   client that cached the ingest server it was handed once configures the next channel's
//!   encoder correctly, and nothing of a channel's own identity is in it — which channel a
//!   publish reaches is carried by the stream key, exactly as on AWS. What ANSWERS there is
//!   this deployment's own contribute plane ([`super::ensure_ingest_plane`]), which speaks
//!   RTMP and RTMPS on one socket of the core's, so a publisher that resolves the announced
//!   name reaches this machine's interface the plane is bound on. The `srt.endpoint` beside
//!   it names the same ingest server because one socket serves the channel's ingest whatever
//!   wire reaches it — the value is the INGEST SERVER's address, which is what the recording
//!   holds for both members, and no SRT plane is claimed for it: this emulator answers RTMP
//!   and RTMPS there and nothing else, and no plane of this deployment is found at the port
//!   an SRT ingest URL names.
//! * `playbackUrl` is a URL a player FETCHES ("URL of the master playlist, required by the
//!   video player to play the HLS stream", `Stream$playbackUrl`), so it keeps the `https`
//!   scheme and the playlist path a channel's manifest is laid out at ([`playback_path`]:
//!   the Region, the account and the channel id, all three read off the channel's own ARN) —
//!   and its AUTHORITY is the one this emulator is reached at ([`announced_authority`]), the
//!   one address a client of this emulator resolves. What ANSWERS that URL is this
//!   deployment's own playback plane ([`super::playback_plane`]), claimed by the PATH the URL
//!   carries — the whole identity of the channel is in that path, which is what survives
//!   moving the value off AWS's own hostname and onto the address this process serves.
//!
//! The name is never one AWS publishes its own endpoints at: a URL a service hands a client
//! is a URL the client FETCHES, so one in a zone AWS serves would send the client out of the
//! emulated environment carrying the credentials it is holding, and reach no channel of this
//! emulator at all.
//!
//! Both are therefore composed at PROJECTION time, per request ([`announced_channel`],
//! [`announced_stream`]), and neither is stored: a channel reached through one addressing
//! is never answered another addressing's, and a read composes the values without writing
//! anything.
//!
//! Nothing here is ever CONNECTED to. This module formats strings into a response and holds
//! no outbound client, socket or resolver; what it reports is a name for the interface a
//! socket of this process is bound on and the address this process is served at, so no value
//! it reports leads off this machine.

use super::*;

/// The scheme-and-separator prefix a playback URL carries: playback is fetched over TLS, and
/// every listener of this process presents the core's certificate.
const PLAYBACK_URL_PREFIX: &str = "https://";

/// The path AWS serves a channel's HLS master playlist at, which is what a `playbackUrl`
/// carries after its authority.
///
/// Read by the plane that SERVES that path too ([`super::playback_plane`]), so the address
/// this module announces and the path that module answers are one layout.
pub(crate) const PLAYBACK_PATH_PREFIX: &str = "/api/video/v1";

/// The extension of that playlist: an HLS master playlist.
const PLAYBACK_PATH_SUFFIX: &str = ".m3u8";

/// One channel as this service ANNOUNCES it to the request in `ctx`, contributing to the
/// plane open at `contribute`: the record it holds, with the contribute server the plane
/// really answers at and the playback URL composed for the addressing that request reached
/// this emulator through.
///
/// `contribute` is the `host:port` this deployment's contribute plane answers on
/// ([`super::contribute_authority`], read off the store the caller already holds), or `None`
/// for a deployment that could open none — and then the channel announces no contribute
/// address at all, for either member, because an address nothing answers on is the one thing
/// a member whose whole purpose is to be dialed may not carry.
///
/// Every operation that answers a `Channel` runs its record through this, so the single
/// read, the batch read, the create and the update all announce one pair of addresses. The
/// `srt` block keeps the passphrase the create generated and stored — the secret is the
/// channel's, while the endpoint beside it is the account's contribute server.
#[must_use]
pub fn announced_channel(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    contribute: Option<&str>,
    channel: Channel,
) -> Channel {
    let ingest_endpoint = contribute.map(announced_ingest_endpoint);
    let playback_url = channel
        .arn
        .as_deref()
        .and_then(|arn| announced_playback_url(ctx, arn));
    let srt = channel.srt.map(|srt| crate::ops::types::Srt {
        endpoint: ingest_endpoint.clone(),
        ..srt
    });
    Channel {
        ingest_endpoint,
        playback_url,
        srt,
        ..channel
    }
}

/// The INGEST SERVER a channel announces, for a contribute plane answering at the socket
/// `contribute`: the resolvable host name of the interface that socket is bound on
/// ([`announced_host_name`]), carrying no port.
///
/// The port is the one half of the address the CLIENT supplies — RTMPS' 443, RTMP's 1935,
/// SRT's own — which is why the announced value carries none.
///
/// The plane itself reads this to record the addresses it answers at
/// ([`super::ensure_ingest_plane`]), so the name the control plane announces and the name
/// that plane answers on cannot drift apart.
pub(crate) fn announced_ingest_endpoint(contribute: &str) -> String {
    announced_host_name(contribute)
}

/// One live stream as this service announces it: "the stream is played back from its
/// channel's own URL", so the member is composed from the channel the stream is ingested
/// on, by the same rule [`announced_channel`] applies.
#[must_use]
pub fn announced_stream(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    stream: Stream,
) -> Stream {
    let playback_url = stream
        .channel_arn
        .as_deref()
        .and_then(|arn| announced_playback_url(ctx, arn));
    Stream {
        playback_url,
        ..stream
    }
}

/// The absolute URL a player fetches the channel `channel_arn` names at, or `None` when
/// that ARN names no channel — in which case there is no channel to compose a URL for and
/// the member is reported as absent rather than as a URL to nowhere.
///
/// AWS's own scheme and path layout, on the authority this emulator is reached at
/// ([`announced_authority`]): the whole identity of the channel is in the path
/// ([`playback_path`]), which is what survives moving the value off AWS's hostname and onto
/// the address this process really serves the playlist on.
#[must_use]
pub fn announced_playback_url(
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    channel_arn: &str,
) -> Option<String> {
    let (region, account, channel_id) = channel_of_arn(channel_arn)?;
    Some(format!(
        "{PLAYBACK_URL_PREFIX}{}{}",
        announced_authority(ctx),
        playback_path(region, account, channel_id)
    ))
}

/// The `host[:port]` this emulator ANSWERS a fetched URL at, for the request in `ctx`, with
/// its host read as a NAME ([`announced_host_name`]) — because a player resolves that host
/// and validates the certificate it is presented against it — and the port it was reached
/// on kept, because the player fetches the URL exactly as it stands.
///
/// The address itself is the workspace's one composition of that reading
/// ([`::service_common::data_plane_addressing::announced_emulator_authority`]): the
/// emulator's own endpoint this request addressed, else the address this process is served
/// at, else the base an emulator served on no port at all reports — the order every data
/// plane served at this emulator's front door announces an address in.
fn announced_authority(ctx: &::smithy_server_runtime::OperationContext<'_>) -> String {
    named_authority(
        &::service_common::data_plane_addressing::announced_emulator_authority(
            ctx.parts(),
            ctx.endpoint().as_str(),
        ),
    )
}

/// `authority` with its host read as a NAME ([`announced_host_name`]) and the port it
/// carries kept as it is — an authority naming no port is answered as the name alone,
/// because this emulator is then reached at that scheme's own default, and so is one whose
/// port is outside the range a socket can carry, which names no port anything is reached at.
fn named_authority(authority: &str) -> String {
    let host = announced_host_name(authority);
    match ::service_common::data_plane_addressing::addressed_port(Some(authority))
        .and_then(|port| u16::try_from(port).ok())
    {
        Some(port) => ::service_common::data_plane_addressing::host_port_authority(&host, port),
        None => host,
    }
}

/// The resolvable HOST NAME this emulator may announce for the interface the `host[:port]`
/// `authority` names: the workspace's one reading of that question
/// ([`::service_common::data_plane_addressing::announced_zone_of_authority`]), which answers
/// the host's own name for an authority that names one and the reserved loopback name for an
/// address literal — the name RFC 6761 reserves for the interface the core binds its
/// listeners on, which every client of this machine resolves to that interface, and the one
/// name an address literal has.
///
/// Never a host AWS publishes its own endpoints at: that reading answers the loopback name
/// for one of those too, so a caller that addressed AWS's own hostname is still announced an
/// address of this emulator's.
fn announced_host_name(authority: &str) -> String {
    ::service_common::data_plane_addressing::announced_zone_of_authority(authority)
}

/// The path a channel's master playlist is served at:
/// `/api/video/v1/<region>.<account>.channel.<channel-id>.m3u8`, the layout AWS's own
/// playback URLs carry — the whole identity of the channel, which is why it survives
/// moving the value off AWS's hostname and onto the address this emulator serves.
fn playback_path(region: &str, account: &str, channel_id: &str) -> String {
    format!(
        "{PLAYBACK_PATH_PREFIX}/{region}.{account}.channel.{channel_id}{PLAYBACK_PATH_SUFFIX}"
    )
}

/// The Region, the account and the channel id a `ChannelArn` names
/// (`arn:aws:ivs:<region>:<account>:channel/<id>`, the form the modelled `ChannelArn`
/// pattern pins), or `None` for a value that is not one.
///
/// The one reader of that form: the plane that serves a channel's playback path resolves
/// the channel a path names by comparing the identity in the path with the identity each
/// stored ARN carries ([`super::playback_plane::playback_channel_arn`]).
pub(crate) fn channel_of_arn(arn: &str) -> Option<(&str, &str, &str)> {
    let segments: Vec<&str> = arn.splitn(6, ':').collect();
    let [_, _, _, region, account, resource] = segments[..] else {
        return None;
    };
    let id = resource.strip_prefix("channel/")?;
    (!region.is_empty() && !account.is_empty() && !id.is_empty())
        .then_some((region, account, id))
}
