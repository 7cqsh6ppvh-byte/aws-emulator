// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the two ADDRESSES every channel this service reports announces,
//! driven over the wire through `MultiServiceRouter::dispatch` on the harness
//! `channel_lifecycle` owns.
//!
//! The rules under test, each stated once and then exercised over a SET of inputs:
//!
//! 1. A member this API fills with the address of a plane a client DIALS announces a
//!    resolvable HOST NAME of the interface this emulator answers that plane on, reachable
//!    from outside this process, and carries a PORT only where the client cannot supply one.
//!    A channel's `ingestEndpoint`, and the `srt.endpoint` that equals it, is therefore the
//!    NAME of the interface the core bound this deployment's contribute socket on — no port,
//!    no scheme, no path, and no address literal — so a broadcaster composes
//!    `rtmps://<ingestEndpoint>:443/app/<streamKey>` with the protocol's own port, as AWS's
//!    publish recipe does, and gets one authority carrying one port.
//! 2. A member that carries a URL the client FETCHES exactly as it stands keeps the `https`
//!    scheme and the playlist path `/api/video/v1/<region>.<account>.channel.<id>.m3u8`,
//!    with the Region, the account and the channel id read off the channel's own ARN, and its
//!    AUTHORITY is one this emulator ANSWERS on: the NAME of the address the caller reached
//!    this emulator at, with the port it was reached on — the whole of what a client of this
//!    emulator resolves and fetches.
//! 3. That authority comes from the CALLER's own addressing: the address the request carried
//!    for a client that reached this emulator directly, the address this process is SERVED at
//!    for a client that addressed one of AWS's own hosts instead, and the base an emulator
//!    served on no port at all reports when there is neither — never a host AWS publishes its
//!    own endpoints at. The contribute address is a socket this deployment bound, so every
//!    caller is told that one address whatever addressing reached this emulator.
//! 4. Every projection of one channel agrees: the create, the single read, the batch read,
//!    the update and the live stream read off that channel all announce the same addresses
//!    for the same caller, and a read announces its own caller's addresses without changing
//!    what a later caller is told.
//! 5. The contribute address is the ACCOUNT's, not a channel's: every channel of the account
//!    reports the SAME `ingestEndpoint`, whatever Region its credential scope names and
//!    whatever the channel's own id is, and a read or an update does not move it.
//! 6. The announced contribute name is SERVED: it resolves — over a real socket, the way a
//!    publisher outside this process dials it, at the port the core assigned the plane — and
//!    the authority the publish recipe composes from it, the name plus the protocol's own
//!    port, is answered by a server that speaks RTMP through the register a client inside
//!    this emulator resolves an announced address with. A port no plane of this deployment
//!    answers at — the one an SRT ingest URL names, since this emulator serves no SRT — is
//!    served by nothing.
//! 7. The announced playback URL is SERVED: fetched exactly as it stands, by a client that
//!    holds nothing but the value it was handed, it is answered by this service's own
//!    playback plane — while a URL of the same form naming a channel this store does not
//!    hold is answered by nobody here, exactly as an address this emulator never announced.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use service_com_amazonaws_ivs_amazoninteractivevideoservice::state;

use super::channel_lifecycle::{text, Ivs, AUTHORIZATION};

/// The playlist path AWS serves a channel's master manifest at, ahead of the channel's
/// identity: `Channel$playbackUrl` is the "Channel playback URL" and `Stream$playbackUrl`
/// the "URL of the master playlist, required by the video player to play the HLS stream"
/// (`smithy_query(query="shape",shape="Channel,Stream")`); neither shape constrains the
/// value, so the path AWS's recorded playback URLs carry is the form under test.
const PLAYBACK_PATH_PREFIX: &str = "/api/video/v1";

/// The suffix of that path.
const PLAYBACK_PATH_SUFFIX: &str = ".m3u8";

/// The ports a client APPENDS to the ingest server it was handed when it composes a publish
/// URL: RTMPS' 443, which AWS's documented recipe
/// (`rtmps://<ingestEndpoint>:443/app/<streamKey>`) names, and RTMP's own 1935 — the two
/// wires this deployment's contribute plane serves. The announced member carries no port, so
/// these are the authorities a publisher really dials.
const PUBLISH_PORTS: [u16; 2] = [443, 1935];

/// The port an SRT ingest URL names on AWS. The `srt.endpoint` a channel announces is the
/// same value as its `ingestEndpoint` — one ingest server for both, as the recording holds —
/// and this deployment answers no SRT, so no plane may be found at that port of the announced
/// host: a reachability this deployment does not provide must not be claimed.
const SRT_PORT: u16 = 9000;

/// The name RFC 6761 section 6.3 reserves for the LOOPBACK interface, which every client of
/// this machine resolves to the interface the core binds its listeners on — and therefore the
/// one name an address literal of that interface has.
const LOOPBACK_NAME: &str = "localhost";

/// Hosts no address this emulator announces may name: a value on one of these leaves the
/// sandbox, because nothing here answers on an Amazon production host.
const FOREIGN_DOMAINS: [&str; 2] = ["live-video.net", "amazonaws.com"];

/// A SigV4 `Authorization` header in `region`'s credential scope, which is how a request
/// names the Region it is addressed to (and therefore the Region its resources are minted
/// in).
fn authorization_in(region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTESTIVS/20260101/{region}/ivs/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=\
         0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// The Region, the account and the channel id a `ChannelArn` names
/// (`arn:aws:ivs:<region>:<account>:channel/<id>`).
fn channel_of_arn(arn: &str) -> (String, String, String) {
    let segments: Vec<&str> = arn.splitn(6, ':').collect();
    assert_eq!(
        segments.len(),
        6,
        "a channel ARN has six colon-separated segments, got {arn:?}"
    );
    let id = segments[5]
        .strip_prefix("channel/")
        .unwrap_or_else(|| panic!("a channel ARN names a channel resource, got {arn:?}"));
    (
        segments[3].to_string(),
        segments[4].to_string(),
        id.to_string(),
    )
}

/// The authority (`host[:port]`) of an absolute URL, and the path under it.
fn split_url(url: &str) -> (String, String) {
    let after_scheme = url
        .split_once("://")
        .unwrap_or_else(|| panic!("a playback URL is absolute, got {url:?}"))
        .1;
    match after_scheme.find('/') {
        Some(end) => (
            after_scheme[..end].to_string(),
            after_scheme[end..].to_string(),
        ),
        None => (after_scheme.to_string(), String::new()),
    }
}

/// Rules 1 and 5 on a channel's INGEST address: the NAME of the interface this deployment's
/// contribute plane answers on — `served_at`, which this suite reads off the plane itself
/// rather than from the response — with the `srt.endpoint` beside it the same value, because
/// one ingest server serves a channel's ingest whatever wire reaches it. Answers the value,
/// so a caller can compare it across projections.
pub(crate) fn assert_announced_ingest(
    case: &str,
    member: &str,
    channel: &Value,
    served_at: &str,
) -> String {
    let ingest = text(channel, "ingestEndpoint");
    assert_announced_ingest_host(case, &format!("{member} ingestEndpoint"), &ingest, served_at);
    assert_eq!(
        text(&channel["srt"], "endpoint"),
        ingest,
        "case {case:?}: {member} srt.endpoint must be the channel's ingest endpoint, got {}",
        channel["srt"]
    );
    ingest
}

/// Rule 1 on one announced contribute address: the HOST NAME a client resolves and then
/// dials, which is the name of the interface this deployment's plane is bound on
/// (`served_at`) — a name of this machine's own, carrying NO port and nothing else, so
/// `rtmps://<value>:443/app/<key>` composes into one authority with one port.
fn assert_announced_ingest_host(case: &str, member: &str, announced: &str, served_at: &str) {
    assert_eq!(
        announced, served_at,
        "case {case:?}: {member} must name the interface this deployment's contribute plane \
         answers on, got {announced:?}"
    );
    for forbidden in ["://", "/", "@", " ", ":"] {
        assert!(
            !announced.contains(forbidden),
            "case {case:?}: {member} must be a bare host name carrying no {forbidden:?} (no \
             scheme, no path, no userinfo, no port), got {announced:?}"
        );
    }
    assert!(
        announced.parse::<std::net::IpAddr>().is_err(),
        "case {case:?}: {member} must be a name a client resolves, not an address literal, got \
         {announced:?}"
    );
    for domain in FOREIGN_DOMAINS {
        assert!(
            !::service_common::data_plane_addressing::host_only(announced).ends_with(domain),
            "case {case:?}: {member} must not send a client to a {domain} host, got \
             {announced:?}"
        );
    }
    assert!(
        ::service_common::data_plane_addressing::host_names_the_bound_interface(announced),
        "case {case:?}: {member} must name an interface this emulator bound, got {announced:?}"
    );
}

/// The ingest server every channel of this deployment announces, and the port the core
/// assigned the plane's socket — the half of the address the announced member does not carry,
/// which a publisher supplies from its own protocol.
///
/// Read off the PLANE (`Ivs::contribute_socket`, the `host:port` it records itself as bound
/// at) rather than from any response: that socket is bound on this machine's loopback
/// interface, whose one name is the one RFC 6761 reserves ([`LOOPBACK_NAME`]), so that name is
/// what every caller has to be told.
fn announced_contribute_server(ivs: &Ivs) -> (String, u16) {
    let socket = ivs.contribute_socket();
    let host = ::service_common::data_plane_addressing::host_only(&socket);
    assert!(
        ::service_common::data_plane_addressing::names_the_loopback_interface(host),
        "this deployment's contribute socket is bound on the loopback interface, got {socket:?}"
    );
    (
        LOOPBACK_NAME.to_string(),
        super::live_stream_reads::authority_port(&socket),
    )
}

/// Rules 2 and 3 on one announced playback URL: the `https` scheme, the AUTHORITY this
/// caller reached this emulator at read as a NAME — `answers_at`, which is where the playlist
/// is really served — and the playlist path with the channel's own identity in it. Answers
/// the authority, so a caller can compare it across projections.
fn assert_announced_playback(
    case: &str,
    member: &str,
    url: &str,
    answers_at: &str,
    arn: &str,
) -> String {
    let (region, account, id) = channel_of_arn(arn);
    let (authority, path) = split_url(url);
    assert!(
        url.starts_with("https://"),
        "case {case:?}: {member} must be fetched over https, got {url:?}"
    );
    assert_eq!(
        authority, answers_at,
        "case {case:?}: {member}'s authority must be the one this emulator answers this \
         caller on, got {url:?}"
    );
    // A player resolves that host and checks the certificate it is presented against it, so
    // the authority names a HOST rather than an address literal — and an address literal is
    // the one form of host that carries no name and, for IPv6, the brackets its own colons
    // live in.
    let host = ::service_common::data_plane_addressing::host_only(&authority);
    assert!(
        host.parse::<std::net::IpAddr>().is_err() && !host.contains('['),
        "case {case:?}: {member}'s host must be a name a player can resolve, not an address \
         literal, got {url:?}"
    );
    for domain in FOREIGN_DOMAINS {
        assert!(
            !host.ends_with(domain),
            "case {case:?}: {member} must not send a client to a {domain} host, got {url:?}"
        );
    }
    assert_eq!(
        path,
        format!("{PLAYBACK_PATH_PREFIX}/{region}.{account}.channel.{id}{PLAYBACK_PATH_SUFFIX}"),
        "case {case:?}: {member} must carry the playlist path AWS lays out for this channel, \
         got {url:?}"
    );
    assert_eq!(
        url,
        format!("https://{authority}{path}"),
        "case {case:?}: {member} must be the authority and the path and nothing else, got \
         {url:?}"
    );
    authority
}

/// One addressing a client reaches this emulator through: the base the emulator is served
/// at, the `Host` the client sent, and the AUTHORITY every URL announced to it carries — the
/// address this emulator answers that client on.
struct Addressing {
    case: &'static str,
    /// The base `OperationContext::endpoint` reports, or `None` for an emulator served on
    /// no port at all (the harness default).
    served_at: Option<&'static str>,
    /// The host the client addressed, or `None` for a client that names only this
    /// service's published endpoint on the request URI.
    host: Option<&'static str>,
    /// The `host[:port]` every URL announced to that client must carry: the NAME of the
    /// address that client's own addressing reaches this emulator at, keeping the port it
    /// was reached on, because the client fetches the URL exactly as it stands.
    answers_at: &'static str,
}

/// The addressings this suite spans: rows differ along what rules 1-3 generalise over — how
/// the client addressed this emulator (an address with a port, a name with a port, an IPv6
/// literal, one of AWS's own hostnames, none at all) and whether this emulator is served
/// on a port.
fn addressings() -> Vec<Addressing> {
    vec![
        Addressing {
            case: "an SDK client naming this service's endpoint, on an unserved emulator",
            served_at: None,
            host: None,
            // `smithy_server_runtime::UNSERVED_URL_BASE`: the one base an emulator that is
            // served on no port reports, a name RFC 6761 reserves so that nothing resolves
            // it — which is the honest address for a deployment reachable nowhere.
            answers_at: "emulator.invalid",
        },
        Addressing {
            case: "a client on the loopback address",
            served_at: None,
            host: Some("127.0.0.1:9297"),
            // The interface the client is already talking to, under the one name it has: a
            // player resolves that name and checks the certificate it is presented against
            // it, and the port it dialled is the port the playlist is served on.
            answers_at: "localhost:9297",
        },
        Addressing {
            case: "a client naming the loopback by name, on another port",
            served_at: None,
            host: Some("localhost:40305"),
            answers_at: "localhost:40305",
        },
        Addressing {
            case: "a client on an IPv6 literal",
            served_at: None,
            host: Some("[::1]:9297"),
            // The other spelling of that same interface, announced under the same name.
            answers_at: "localhost:9297",
        },
        Addressing {
            case: "a client that resolves AWS's own hosts, on an emulator served on a port",
            served_at: Some("https://127.0.0.1:40305"),
            host: Some("ivs.us-east-1.amazonaws.com"),
            // A caller that addressed one of AWS's own hosts is announced the one address
            // this process is served at, never the host it addressed.
            answers_at: "localhost:40305",
        },
        Addressing {
            case: "an SDK client on an emulator served at a name",
            served_at: Some("https://emulator.test:8443"),
            host: None,
            answers_at: "emulator.test:8443",
        },
        Addressing {
            case: "a client on the loopback address of an emulator served elsewhere",
            served_at: Some("https://127.0.0.1:40305"),
            host: Some("localhost:9297"),
            answers_at: "localhost:9297",
        },
    ]
}

/// The creates this suite spans, so the rules are asserted over a set of channels rather
/// than one: rows differ along the channel type, the latency mode, the flags, the name and
/// the tags — none of which the announced addresses depend on.
fn create_requests() -> Vec<(&'static str, Value)> {
    vec![
        ("every member defaulted", json!({})),
        ("name only", json!({ "name": "announced" })),
        (
            "basic, normal latency, insecure ingest",
            json!({ "name": "basic_1", "type": "BASIC", "latencyMode": "NORMAL",
                    "insecureIngest": true }),
        ),
        (
            "advanced-hd, authorized, fragmented mp4, tagged",
            json!({ "name": "advanced-hd", "type": "ADVANCED_HD", "authorized": true,
                    "containerFormat": "FRAGMENTED_MP4", "tags": { "env": "prod" } }),
        ),
        ("an empty name", json!({ "name": "" })),
    ]
}

/// Rules 1-4 over the addressing table: every operation that projects a channel announces
/// the one contribute address this deployment serves and the playlist URL of that channel,
/// the latter on the address that caller reaches this emulator at.
#[tokio::test]
async fn every_channel_projection_announces_both_addresses_for_its_own_caller() {
    for addressing in addressings() {
        let Addressing {
            case,
            served_at,
            host,
            answers_at,
        } = addressing;
        let ivs = match served_at {
            Some(base) => Ivs::served_at(base),
            None => Ivs::new(),
        };
        let call = |operation: &'static str, body: Value| {
            let ivs = &ivs;
            async move {
                let reply = ivs.call_as(operation, &body, host, AUTHORIZATION).await;
                assert_eq!(
                    reply.status, 200,
                    "case {case:?}: {operation} must answer HTTP 200, got {} {}",
                    reply.status, reply.body
                );
                reply.body
            }
        };

        // Rules 1 and 2 on the response a client caches at creation time.
        let created = call("CreateChannel", json!({ "name": "announced" })).await;
        let channel = &created["channel"];
        let arn = text(channel, "arn");
        let playback = assert_announced_playback(
            case,
            "CreateChannel $.channel.playbackUrl",
            &text(channel, "playbackUrl"),
            answers_at,
            &arn,
        );
        let ingest = assert_announced_ingest(
            case,
            "CreateChannel $.channel",
            channel,
            &announced_contribute_server(&ivs).0,
        );

        // Rule 4: every other projection of the same channel agrees, for the same caller.
        let read = call("GetChannel", json!({ "arn": arn })).await;
        assert_announced_playback(
            case,
            "GetChannel $.channel.playbackUrl",
            &text(&read["channel"], "playbackUrl"),
            answers_at,
            &arn,
        );
        assert_announced_ingest(case, "GetChannel $.channel", &read["channel"], &ingest);
        let updated = call("UpdateChannel", json!({ "arn": arn, "name": "renamed" })).await;
        assert_announced_playback(
            case,
            "UpdateChannel $.channel.playbackUrl",
            &text(&updated["channel"], "playbackUrl"),
            answers_at,
            &arn,
        );
        assert_announced_ingest(case, "UpdateChannel $.channel", &updated["channel"], &ingest);
        let batch = call("BatchGetChannel", json!({ "arns": [arn] })).await;
        let batched = &batch["channels"][0];
        assert_announced_playback(
            case,
            "BatchGetChannel $.channels[0].playbackUrl",
            &text(batched, "playbackUrl"),
            answers_at,
            &arn,
        );
        assert_announced_ingest(case, "BatchGetChannel $.channels[0]", batched, &ingest);

        // The live stream is played back from its channel's own URL, so the same rule
        // holds for the stream a broadcasting channel reports.
        ivs.with_store_mut(|store| state::start_stream(store, &arn));
        let stream = call("GetStream", json!({ "channelArn": arn })).await;
        assert_announced_playback(
            case,
            "GetStream $.stream.playbackUrl",
            &text(&stream["stream"], "playbackUrl"),
            answers_at,
            &arn,
        );

        // Rules 1 and 2 together: each value is the address of the plane it names — the
        // contribute member is the NAME of the interface this deployment's plane is bound on,
        // which the client completes with its protocol's own port, and the playback URL's
        // authority is the one this emulator answers this caller on, where the playlist path
        // is really served.
        assert_eq!(
            playback, answers_at,
            "case {case:?}: playbackUrl's authority must be the address this emulator answers \
             this caller on, got {playback:?}"
        );
        assert_ne!(
            playback, ingest,
            "case {case:?}: the playback URL is fetched at this emulator's own endpoint and \
             the contribute member names the plane's own interface, got {playback:?} for both"
        );

        // Rule 5: the contribute server is the account's, so nothing of this channel is in
        // it — which channel a publish reaches is carried by the stream key.
        let (_, _, channel_id) = channel_of_arn(&arn);
        assert!(
            !ingest.contains(&channel_id) && !ingest.contains(&arn),
            "case {case:?}: the ingest endpoint must carry no part of the channel's own \
             identity, got {ingest:?} for channel {channel_id:?}"
        );

        // Rule 5's other half: a second channel of the same account contributes to the SAME
        // address, so one encoder configuration serves the next channel.
        let second = call("CreateChannel", json!({ "name": "announced-2" })).await;
        let second_arn = text(&second["channel"], "arn");
        let second_ingest = assert_announced_ingest(
            case,
            "CreateChannel $.channel (second)",
            &second["channel"],
            &ingest,
        );
        assert_announced_playback(
            case,
            "CreateChannel $.channel.playbackUrl (second)",
            &text(&second["channel"], "playbackUrl"),
            answers_at,
            &second_arn,
        );
        assert_eq!(
            second_ingest, ingest,
            "case {case:?}: every channel of the account contributes to one address, got \
             {second_ingest:?} and {ingest:?}"
        );
    }
}

/// Rule 4's other half: a read announces its OWN caller's addresses and changes nothing, so
/// a second caller reached through another addressing is answered its own, and the first
/// caller still gets what it got before.
#[tokio::test]
async fn a_read_through_one_address_does_not_change_what_another_caller_is_told() {
    let ivs = Ivs::new();
    let created = ivs
        .call_as("CreateChannel", &json!({ "name": "shared" }), None, AUTHORIZATION)
        .await;
    let arn = text(&created.body["channel"], "arn");

    // Rows: the addresses two clients of one emulator reach it at, beside the authority each
    // is announced — that address under the one name its interface has — each read twice so
    // the second read of the first address proves the first read of the second changed
    // nothing. The other addressings — a client that resolves AWS's own hosts, an emulator
    // served at a name — are spanned by the table of
    // `every_channel_projection_announces_both_addresses_for_its_own_caller`.
    let addresses = [
        ("127.0.0.1:9297", "localhost:9297"),
        ("localhost:40305", "localhost:40305"),
        ("[::1]:8443", "localhost:8443"),
    ];
    for round in 1..=2 {
        for (host, announced_at) in addresses {
            let case = format!("round {round} at {host}");
            let read = ivs
                .call_as("GetChannel", &json!({ "arn": arn }), Some(host), AUTHORIZATION)
                .await;
            assert_eq!(
                read.status, 200,
                "case {case:?}: GetChannel must answer HTTP 200, got {} {}",
                read.status, read.body
            );
            assert_announced_playback(
                &case,
                "GetChannel $.channel.playbackUrl",
                &text(&read.body["channel"], "playbackUrl"),
                announced_at,
                &arn,
            );
            assert_announced_ingest(
                &case,
                "GetChannel $.channel",
                &read.body["channel"],
                &announced_contribute_server(&ivs).0,
            );
        }
    }
}

/// Rule 5: the ingest server is the ACCOUNT's, not a channel's — one contribute address for
/// every channel of the account whatever Region its caller's credential scope names,
/// carrying no part of the channel's own identity, and unmoved by a read or an update.
#[tokio::test]
async fn the_ingest_endpoint_is_the_accounts_and_not_a_channels() {
    let ivs = Ivs::new();
    // Rows: the Regions a caller's credential scope can name — ordinary Region codes and
    // the shapes around them (a one-character one, a digit-bearing one) — each with the
    // whole create table driven through it. None of them may change the contribute address,
    // because this one deployment is what every channel of the account contributes to.
    let regions = [
        "us-east-1",
        "us-west-2",
        "ap-southeast-2",
        "a",
        "us-gov-west-1",
        "x1-2-3",
    ];
    let mut announced: BTreeSet<String> = BTreeSet::new();

    for region in regions {
        let authorization = authorization_in(region);
        for (row, request) in create_requests() {
            let case = format!("{region}: {row}");
            let created = ivs
                .call_as("CreateChannel", &request, None, &authorization)
                .await;
            assert_eq!(
                created.status, 200,
                "case {case:?}: CreateChannel must answer HTTP 200, got {} {}",
                created.status, created.body
            );
            let channel = &created.body["channel"];
            let arn = text(channel, "arn");
            let ingest = assert_announced_ingest(
                &case,
                "CreateChannel $.channel",
                channel,
                &announced_contribute_server(&ivs).0,
            );
            // The channel's own Region is in its ARN, and therefore in the playlist PATH of
            // its playback URL, while the URL's authority is this emulator's own (here the
            // base an unserved emulator reports, since this caller named no host); the create
            // minted the channel in the Region its caller signed for.
            assert_announced_playback(
                &case,
                "CreateChannel $.channel.playbackUrl",
                &text(channel, "playbackUrl"),
                "emulator.invalid",
                &arn,
            );
            let (arn_region, _, channel_id) = channel_of_arn(&arn);
            assert_eq!(
                arn_region, region,
                "case {case:?}: a channel is minted in the Region its caller signed for, got \
                 {arn:?}"
            );

            // The ingest server is not the channel: nothing of the channel's own identity
            // is in the address it contributes to.
            assert!(
                !ingest.contains(&channel_id) && !ingest.contains(&arn),
                "case {case:?}: the ingest endpoint must carry no part of the channel's \
                 own identity, got {ingest:?} for channel {channel_id:?}"
            );

            // Rule 5 on every other projection of the same channel: a read, an update and
            // a batch read all report the contribute address the create reported.
            let read = ivs
                .call_as("GetChannel", &json!({ "arn": arn }), None, &authorization)
                .await;
            assert_eq!(
                text(&read.body["channel"], "ingestEndpoint"),
                ingest,
                "case {case:?}: GetChannel must answer the ingest endpoint the create \
                 reported, got {}",
                read.body["channel"]
            );
            let updated = ivs
                .call_as(
                    "UpdateChannel",
                    &json!({ "arn": arn, "latencyMode": "NORMAL" }),
                    None,
                    &authorization,
                )
                .await;
            assert_eq!(
                text(&updated.body["channel"], "ingestEndpoint"),
                ingest,
                "case {case:?}: an update must not move the account's ingest endpoint, \
                 got {}",
                updated.body["channel"]
            );
            let batch = ivs
                .call_as(
                    "BatchGetChannel",
                    &json!({ "arns": [arn] }),
                    None,
                    &authorization,
                )
                .await;
            assert_eq!(
                text(&batch.body["channels"][0], "ingestEndpoint"),
                ingest,
                "case {case:?}: a batch read must answer the same ingest endpoint as the \
                 single read, got {}",
                batch.body["channels"][0]
            );

            announced.insert(ingest);
        }
    }

    assert_eq!(
        announced.len(),
        1,
        "every channel of this account ingests on ONE contribute host, whatever Region \
         its caller named, got {announced:?}"
    );
}

/// Rule 6: the contribute name a channel announces is SERVED by this deployment's contribute
/// plane — which is the one thing a member whose whole purpose is to be resolved and dialed
/// has to be.
///
/// Each row takes the value the create announced AS IT STANDS and dials it the way a
/// publisher does: once over a real socket, resolving the announced NAME itself — the way an
/// encoder outside this process reaches it — at the port the core assigned the plane, which
/// is the half of the address the member does not carry; and once through the register a
/// client inside this emulator resolves an announced address with, at each port AWS's publish
/// recipe APPENDS to the ingest server it was handed. Rows differ along how the caller read
/// the value (a client on the loopback address, one naming the loopback by name, one on an
/// IPv6 literal), none of which may change what this deployment serves. The closing row is a
/// port no plane of this deployment answers at — the one an SRT ingest URL names, because
/// this emulator serves no SRT.
#[tokio::test]
async fn the_announced_ingest_address_is_served_by_the_contribute_plane() {
    let ivs = Ivs::new();
    let callers = [
        ("a client on the loopback address", "127.0.0.1:9297"),
        ("a client naming the loopback by name", "localhost:40305"),
        ("a client on an IPv6 literal", "[::1]:9297"),
    ];
    let planes = ivs.dialable_planes();
    let mut announced: BTreeSet<String> = BTreeSet::new();

    for (case, host) in callers {
        let created = ivs
            .call_as("CreateChannel", &json!({ "name": "dialed" }), Some(host), AUTHORIZATION)
            .await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: CreateChannel must answer HTTP 200, got {} {}",
            created.status, created.body
        );
        let (server, port) = announced_contribute_server(&ivs);
        let ingest = assert_announced_ingest(
            case,
            "CreateChannel $.channel",
            &created.body["channel"],
            &server,
        );

        // A publisher OUTSIDE this process has nothing but the value it was handed and a port
        // to complete it with: it RESOLVES the announced name with the machine's own resolver
        // and opens a socket of its own. The name is the reserved loopback one this case has
        // just pinned, so it is dialled as the literal "localhost" — the target of this socket
        // is this machine and nothing else — at the port the core assigned the plane, which is
        // the port this deployment really accepts on. What answers SPEAKS the protocol the
        // member is for: the server half of an RTMP handshake completes on the connection,
        // through the one handshake this crate's suites share with the publisher in
        // `live_stream_reads.rs`.
        assert_eq!(
            ingest, LOOPBACK_NAME,
            "case {case:?}: the announced ingest server is the name of this machine's loopback \
             interface, got {ingest:?}"
        );
        let mut dialled = ::tokio::net::TcpStream::connect(("localhost", port))
            .await
            .unwrap_or_else(|error| {
                panic!("case {case:?}: {ingest}:{port} must accept a connection: {error}")
            });
        super::channel_lifecycle::rtmp_handshake(&mut dialled)
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: {ingest} must answer RTMP: {error}"));

        // And a client INSIDE this emulator, composing the publish URL the way AWS documents
        // it, resolves the announced name plus the protocol's own port to this service's own
        // plane, which answers the same wire there.
        for asked in PUBLISH_PORTS {
            let resolved = planes.dialable(&ingest, asked);
            let served = resolved.as_ref().map(|dialed| dialed.served_by.clone());
            assert_eq!(
                served.as_deref(),
                Some("ivs"),
                "case {case:?}: {ingest}:{asked} must be served by this service's contribute \
                 plane, got {served:?}"
            );
            let mut in_process = resolved
                .expect("the announced address resolves to a plane")
                .plane
                .dial(None)
                .await
                .unwrap_or_else(|error| {
                    panic!(
                        "case {case:?}: {ingest}:{asked} must accept an in-process connection: \
                         {error}"
                    )
                });
            super::channel_lifecycle::rtmp_handshake(&mut in_process)
                .await
                .unwrap_or_else(|error| {
                    panic!("case {case:?}: {ingest}:{asked} must answer RTMP in process: {error}")
                });
        }

        announced.insert(ingest);
    }
    assert_eq!(
        announced.len(),
        1,
        "every caller is told the one contribute server this deployment serves, got \
         {announced:?}"
    );

    // A port nothing of this deployment answers at is served by nothing, so the register
    // answers for the ports this plane really has and not for every port of this machine.
    let server = announced
        .iter()
        .next()
        .expect("a created channel announced a contribute server")
        .clone();
    let (_, served_port) = announced_contribute_server(&ivs);
    let case = "the port an SRT ingest URL names";
    assert_ne!(
        SRT_PORT, served_port,
        "case {case:?}: the core must not have bound the port this case asks about"
    );
    assert!(
        !PUBLISH_PORTS.contains(&SRT_PORT),
        "case {case:?}: the port this case asks about is none a publisher appends"
    );
    let nothing = planes.dialable(&server, SRT_PORT);
    assert!(
        nothing.is_none(),
        "case {case:?}: {server}:{SRT_PORT} must be served by nothing, got {nothing:?}"
    );
}

/// Rule 1, from the CLIENT's side: the publish URL a broadcaster composes from what the
/// create handed it — the announced ingest server plus its own protocol's port, which is the
/// recipe AWS documents for `rtmps://` and the same one an `rtmp://` encoder follows —
/// PARSES to one authority carrying one port, and that authority is served by this
/// deployment's contribute plane.
///
/// This is what a member that already carried a port breaks: the composition yields an
/// authority with two of them, which no URL parser accepts, so nothing is dialed at all.
/// Rows differ along what the rule generalises over: the wire the encoder opens (and
/// therefore the port it appends), and the channel it publishes to — the ingest server is the
/// account's, so each channel's own stream key is the only part of the URL that is its own.
#[tokio::test]
async fn the_publish_url_a_client_composes_parses_to_one_authority_and_is_served() {
    let ivs = Ivs::new();
    let planes = ivs.dialable_planes();
    // The wires this plane serves, each with the port its scheme is dialed on: AWS's
    // documented recipe `rtmps://<ingestEndpoint>:443/app/<streamKey>` and the `rtmp://`
    // 1935 of an encoder that opens in the clear.
    let wires = [("rtmps", PUBLISH_PORTS[0]), ("rtmp", PUBLISH_PORTS[1])];

    for (row, request) in create_requests() {
        let created = ivs
            .call_as("CreateChannel", &request, Some("127.0.0.1:9297"), AUTHORIZATION)
            .await;
        assert_eq!(
            created.status, 200,
            "case {row:?}: CreateChannel must answer HTTP 200, got {} {}",
            created.status, created.body
        );
        let ingest = assert_announced_ingest(
            row,
            "CreateChannel $.channel",
            &created.body["channel"],
            &announced_contribute_server(&ivs).0,
        );
        let key = text(&created.body["streamKey"], "value");

        for (scheme, port) in wires {
            let case = format!("{row} over {scheme}");
            // Composed exactly as a broadcaster composes it, then read back by a real URL
            // parser rather than by this suite's own splitting.
            let published = format!("{scheme}://{ingest}:{port}/app/{key}");
            let parsed = ::http::Uri::try_from(published.as_str()).unwrap_or_else(|error| {
                panic!("case {case:?}: {published} must parse as a URL: {error}")
            });
            let authority = parsed
                .authority()
                .unwrap_or_else(|| panic!("case {case:?}: {published} must name an authority"));
            assert_eq!(
                (authority.host(), authority.port_u16()),
                (ingest.as_str(), Some(port)),
                "case {case:?}: the composed authority must be the announced ingest server \
                 and the protocol's own port, got {authority}"
            );
            assert_eq!(
                authority.as_str().matches(':').count(),
                1,
                "case {case:?}: the composed authority must carry ONE port, got {authority}"
            );
            assert_eq!(
                parsed.path(),
                format!("/app/{key}"),
                "case {case:?}: the composed path must be the application and the stream key, \
                 got {published}"
            );

            // And that authority is this deployment's to answer: a client of this emulator
            // that dials what it composed reaches this service's own contribute plane, which
            // speaks the wire the scheme names.
            let resolved = planes.dialable(authority.host(), port);
            let served = resolved.as_ref().map(|dialed| dialed.served_by.clone());
            assert_eq!(
                served.as_deref(),
                Some("ivs"),
                "case {case:?}: {authority} must be served by this service's contribute plane, \
                 got {served:?}"
            );
            let mut conn = resolved
                .expect("the composed authority resolves to a plane")
                .plane
                .dial(None)
                .await
                .unwrap_or_else(|error| {
                    panic!("case {case:?}: {authority} must accept a connection: {error}")
                });
            super::channel_lifecycle::rtmp_handshake(&mut conn)
                .await
                .unwrap_or_else(|error| {
                    panic!("case {case:?}: {authority} must answer RTMP: {error}")
                });
        }
    }
}

/// Rule 7: the playback URL a channel announces is SERVED — fetched exactly as it stands by
/// a client that holds nothing but the value it was handed, it is answered by this service's
/// own playback plane, which is the one thing a member whose whole purpose is to be fetched
/// has to be.
///
/// Rows differ along the Region the caller's credential scope names, which travels in the
/// playlist path, and along the address the caller reached this emulator at, which is the
/// URL's authority: each pair is a URL of its own and each has to be answered. The closing
/// rows are the URLs this emulator announced for nothing — the playlist path of a channel it
/// never held, and the path of one it DELETED — which this plane claims no longer, because
/// the paths it answers are a projection of the channels this store holds.
#[tokio::test]
async fn the_announced_playback_url_is_served_by_this_services_playback_plane() {
    let ivs = Ivs::new();
    // The Regions a caller's credential scope can name, including the label shapes around an
    // ordinary Region code — the same set the contribute rule is driven over.
    let regions = ["us-east-1", "us-west-2", "ap-southeast-2", "a", "x1-2-3"];
    // The addresses a client reaches this emulator at, each beside the authority a URL
    // announced to that client carries — that address under the one name its interface has —
    // cycled over those Regions so the URLs this suite fetches span both.
    let hosts = [
        ("127.0.0.1:9297", "localhost:9297"),
        ("localhost:40305", "localhost:40305"),
        ("[::1]:8443", "localhost:8443"),
    ];
    let mut announced: BTreeSet<String> = BTreeSet::new();
    // Each channel beside the URL it was announced, so the rows below can delete one and
    // fetch the URL it had.
    let mut created_channels: Vec<(String, String)> = Vec::new();

    for (region, (host, announced_at)) in regions.into_iter().zip(hosts.into_iter().cycle()) {
        let case = format!("a channel in {region} read at {host}");
        let created = ivs
            .call_as(
                "CreateChannel",
                &json!({ "name": "resolved" }),
                Some(host),
                &authorization_in(region),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: CreateChannel must answer HTTP 200, got {} {}",
            created.status, created.body
        );
        let channel = &created.body["channel"];
        let arn = text(channel, "arn");
        let url = text(channel, "playbackUrl");
        assert_announced_playback(
            &case,
            "CreateChannel $.channel.playbackUrl",
            &url,
            announced_at,
            &arn,
        );

        // And the URL as announced is this emulator's to answer: the plane claims the path
        // the URL carries and reports that nothing is packaged for a channel no publisher has
        // reached yet, with no body of its own.
        assert_served_by_the_playback_plane(&case, &ivs, &url).await;
        announced.insert(url.clone());
        created_channels.push((arn, url));
    }

    assert_eq!(
        announced.len(),
        regions.len(),
        "each channel is played back from a playlist path of its own, got {announced:?}"
    );

    // A create that is REFUSED announces no channel, so this plane claims no path for one:
    // the paths it answers follow the channels this store persisted, not the calls it was
    // sent.
    let refused_region = "eu-west-1";
    let refused = ivs
        .call_as(
            "CreateChannel",
            // `containerFormat` must be FRAGMENTED_MP4 when multitrack input is enabled
            // (`Channel$containerFormat`, `smithy_query(query="shape",shape="Channel")`), so
            // this request is refused before anything is persisted.
            &json!({ "name": "refused", "containerFormat": "TS",
                     "multitrackInputConfiguration": { "enabled": true } }),
            Some("127.0.0.1:9297"),
            &authorization_in(refused_region),
        )
        .await;
    assert_eq!(
        refused.status, 400,
        "case \"a refused create\": CreateChannel must refuse that pair, got {} {}",
        refused.status, refused.body
    );

    // The account every channel of this deployment is minted in, read off a channel this
    // store really holds rather than written out here, so the rows below differ from an
    // announced URL in the channel alone.
    let held_arn = created_channels
        .first()
        .map(|(arn, _)| arn.clone())
        .expect("a created channel announced a playback URL");
    let (_, account, _) = channel_of_arn(&held_arn);

    // A URL of the right FORM naming a channel this store does not hold is claimed by nobody
    // here: the Region only a refused create named, a Region no channel was created in, and a
    // channel id nothing was minted for.
    for (case, url) in [
        (
            "the playlist path a refused create would have announced",
            playback_url_for("127.0.0.1:9297", refused_region, &account, "ffffffffffff"),
        ),
        (
            "a playlist path in a Region no channel was created in",
            playback_url_for("127.0.0.1:9297", "eu-central-1", &account, "0123456789ab"),
        ),
        (
            "a channel id nothing was minted for",
            playback_url_for("127.0.0.1:9297", "us-east-1", &account, "000000000000"),
        ),
    ] {
        assert_unclaimed_playback(case, &ivs, &url).await;
    }

    // And the paths this plane answers follow the channels the store HOLDS, not the ones it
    // once held: the URL of a deleted channel is claimed by nobody, while a channel that is
    // still held keeps being served its own.
    let (deleted_arn, deleted_url) = created_channels
        .first()
        .cloned()
        .expect("a created channel announced a playback URL");
    let deleted = ivs
        .call_as(
            "DeleteChannel",
            &json!({ "arn": deleted_arn }),
            Some("127.0.0.1:9297"),
            AUTHORIZATION,
        )
        .await;
    assert_eq!(
        deleted.status, 204,
        "case \"a deleted channel\": DeleteChannel must answer HTTP 204, got {} {}",
        deleted.status, deleted.body
    );
    assert_unclaimed_playback("the deleted channel's playback URL", &ivs, &deleted_url).await;
    for (arn, url) in created_channels.iter().skip(1) {
        assert_served_by_the_playback_plane(&format!("the channel {arn} is still held"), &ivs, url)
            .await;
    }
}

/// Rule 7 on one announced URL: fetched as it stands it is answered by THIS service's playback
/// plane, which reports that nothing is packaged for a channel no publisher has reached yet —
/// a 404 carrying no body of its own.
async fn assert_served_by_the_playback_plane(case: &str, ivs: &Ivs, url: &str) {
    let fetched = ivs.fetch(url).await;
    assert_eq!(
        fetched.status, 404,
        "case {case:?}: the announced URL {url} must be answered by this service's playback \
         plane, got {} {:?}",
        fetched.status, fetched.body
    );
    assert!(
        fetched.body.is_empty(),
        "case {case:?}: a channel nothing publishes to serves no playlist, got {:?}",
        fetched.body
    );
}

/// The other half of rule 7: a URL this emulator announced for NOTHING is claimed by no
/// service of it, so what answers is the envelope the front door answers an address nobody
/// published with — never this plane's own bodiless 404, which would say the path belongs to a
/// channel this store holds.
async fn assert_unclaimed_playback(case: &str, ivs: &Ivs, url: &str) {
    let fetched = ivs.fetch(url).await;
    assert!(
        fetched.status == 404 && fetched.body.contains("UnknownService"),
        "case {case:?}: {url} names no channel this store holds, so nothing here may claim \
         it, got {} {:?}",
        fetched.status,
        fetched.body
    );
}

/// The URL a channel of `region` in `account` with the id `channel_id` would be announced to a
/// client that reached this emulator at `authority`: the layout rule 2 states, composed here
/// so a row can name a channel this store never held.
fn playback_url_for(authority: &str, region: &str, account: &str, channel_id: &str) -> String {
    format!(
        "https://{authority}{PLAYBACK_PATH_PREFIX}/{region}.{account}.channel.{channel_id}\
         {PLAYBACK_PATH_SUFFIX}"
    )
}
