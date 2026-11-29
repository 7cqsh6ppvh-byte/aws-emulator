// SPDX-License-Identifier: CC0-1.0

//! The configuration members a MediaLive write STORES and every read of that
//! resource reports back, end to end over the restJson1 wire.
//!
//! The rule under test: a member the model declares on a resource's write and on
//! the shapes its reads answer with is stored verbatim by the write and reported,
//! unchanged, by every operation that reports that resource — the create's own
//! acknowledgement, the describe, the listing's summary shape and the next update
//! — because each of those answers is read out of the one stored record rather
//! than echoed from the request that happened to carry it. A member the write did
//! not name stays absent.
//!
//! The members asserted here are the ones the current model declares and the
//! earlier one did not: `JpegXsInputSpecification` on every channel-shaped write
//! and read ("Specification of JPEG XS inputs for this channel"), and
//! `MulticastSource`'s `SecondarySourceIp` and `SecondaryUrl` — "the redundant
//! multicast stream (SMPTE 2022-7)" an input pulls beside its primary one
//! (`smithy_query(query="shape",shape="JpegXsInputSpecification,MulticastSource",
//! model_path="services/service-com-amazonaws-medialive-medialive/smithy-model/com-amazonaws-medialive-medialive.json")`).
//!
//! The rows differ along which of the sub-structure's members the write names —
//! every one, each one on its own, none at all, and the structure left out
//! entirely — because that is what the rule generalises over.
//!
//! Every test drives the service the way a client does, through
//! `MultiServiceRouter::dispatch` with real HTTP requests, so what is asserted is
//! the emulator's wire behaviour and not an internal function's return value.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::channel_lifecycle::described_once_in;
use crate::support::{member, resolved_channel_body, resolved_channel_references, resolved_input_body};
use crate::wire::{call, medialive};

/// The wire key of the channel member under test, as the model spells it
/// (`jsonName: "jpegXsInputSpecification"`).
const JPEG_XS: &str = "jpegXsInputSpecification";

/// The wire key of the input member under test.
const MULTICAST: &str = "multicastSettings";

/// `CreateChannel`, answering the channel it acknowledges.
async fn create_channel(router: &MultiServiceRouter, case: &str, body: Value) -> Value {
    let body = resolved_channel_body(router, body).await;
    let (status, response) = call(router, "POST", "/prod/channels", Some(body)).await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateChannel: expected 201, got {status}: {response}"
    );
    response["channel"].clone()
}

/// `UpdateChannel`, answering the channel it acknowledges. A channel only accepts
/// a configuration write once the clock has settled it, so the caller polls for
/// `IDLE` first.
async fn update_channel(router: &MultiServiceRouter, case: &str, id: &str, body: Value) -> Value {
    let body = resolved_channel_references(router, body).await;
    let (status, response) =
        call(router, "PUT", &format!("/prod/channels/{id}"), Some(body)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: UpdateChannel: expected 200, got {status}: {response}"
    );
    response["channel"].clone()
}

/// The summary `ListChannels` reports for the channel `id` names.
async fn listed_channel(router: &MultiServiceRouter, case: &str, id: &str) -> Value {
    let (status, response) = call(router, "GET", "/prod/channels", None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListChannels: expected 200, got {status}: {response}"
    );
    let channels = response["channels"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected a channels list, got {response}"));
    channels
        .into_iter()
        .find(|summary| summary["id"] == json!(id))
        .unwrap_or_else(|| panic!("case {case:?}: expected {id:?} among the listed channels"))
}

/// Rule: a channel's `JpegXsInputSpecification` is stored by the write that names
/// it and reported by the create, the describe, the listing's `ChannelSummary`
/// and the update — and a channel created without one reports none.
///
/// The rows span the sub-structure's members: all three, each one alone, the
/// empty structure, and no structure at all. `Codec` takes an `InputCodec` value
/// ("Input codec. Must be JPEGXS"), `MaximumBitrate` a
/// `JpegXsInputMaximumBitrate` and `Resolution` a `JpegXsInputResolution`, whose
/// published values are `MAX_500_MBPS` and `HD`
/// (`smithy_query(query="shape",shape="JpegXsInputMaximumBitrate,JpegXsInputResolution")`).
#[tokio::test]
async fn a_channel_write_stores_its_jpeg_xs_specification_and_every_read_reports_it() {
    // (case, the specification the create names or `None` for a create that names
    // no member at all)
    let table: [(&str, Option<Value>); 6] = [
        (
            "every member",
            Some(json!({
                "codec": "JPEGXS",
                "maximumBitrate": "MAX_500_MBPS",
                "resolution": "HD",
            })),
        ),
        ("the codec alone", Some(json!({ "codec": "JPEGXS" }))),
        (
            "the maximum bitrate alone",
            Some(json!({ "maximumBitrate": "MAX_500_MBPS" })),
        ),
        ("the resolution alone", Some(json!({ "resolution": "HD" }))),
        ("an empty specification", Some(json!({}))),
        ("no specification at all", None),
    ];

    for (case, specification) in table {
        let router = medialive();
        let mut request = json!({ "name": format!("jpeg-xs-{}", case.replace(' ', "-")) });
        if let Some(specification) = specification.clone() {
            request[JPEG_XS] = specification;
        }

        let expected = specification.clone().unwrap_or(Value::Null);
        let created = create_channel(&router, case, request).await;
        assert_eq!(
            member(&created, JPEG_XS),
            expected,
            "case {case:?}: expected CreateChannel to report the stored specification"
        );

        // The describe reads the same stored record.
        let described = described_once_in(&router, case, created["id"].as_str().unwrap_or(""), "IDLE")
            .await;
        assert_eq!(
            member(&described, JPEG_XS),
            expected,
            "case {case:?}: expected DescribeChannel to report the stored specification"
        );

        // So does the summary shape the listing answers with, which carries the
        // member too.
        let id = created["id"].as_str().unwrap_or_default().to_string();
        let summary = listed_channel(&router, case, &id).await;
        assert_eq!(
            member(&summary, JPEG_XS),
            expected,
            "case {case:?}: expected the ChannelSummary to report the stored specification"
        );

        // An update that names the member REPLACES it; one that does not leaves
        // the stored value alone.
        let renamed = update_channel(&router, case, &id, json!({ "name": "renamed" })).await;
        assert_eq!(
            member(&renamed, JPEG_XS),
            expected,
            "case {case:?}: expected an update that names no specification to keep the \
             stored one"
        );

        let rewritten = json!({ "codec": "JPEGXS", "resolution": "HD" });
        let described = described_once_in(&router, case, &id, "IDLE").await;
        assert_eq!(
            member(&described, JPEG_XS),
            expected,
            "case {case:?}: expected the settled channel to still report the stored \
             specification"
        );
        let updated =
            update_channel(&router, case, &id, json!({ JPEG_XS: rewritten.clone() })).await;
        assert_eq!(
            member(&updated, JPEG_XS),
            rewritten,
            "case {case:?}: expected UpdateChannel to report the specification it stored"
        );
        let described = described_once_in(&router, case, &id, "IDLE").await;
        assert_eq!(
            member(&described, JPEG_XS),
            rewritten,
            "case {case:?}: expected DescribeChannel to report the rewritten specification"
        );
    }
}

/// Rule: an input's multicast sources are stored with every member the request
/// named — the primary `SourceIp`/`Url` and the `SecondarySourceIp`/`SecondaryUrl`
/// of the redundant SMPTE 2022-7 stream — and reported by the create, the
/// describe and the update that rewrites them.
///
/// The rows span which of a source's members the request names: both the primary
/// and the secondary pair, a secondary URL with no secondary address, the primary
/// pair alone, and a list whose two entries differ from each other.
#[tokio::test]
async fn an_input_write_stores_its_redundant_multicast_sources_and_every_read_reports_them() {
    // (case, the sources the create names)
    let table: [(&str, Value); 4] = [
        (
            "a primary and a secondary stream",
            json!([{
                "url": "udp://239.0.0.1:5000",
                "sourceIp": "10.0.0.7",
                "secondaryUrl": "udp://239.0.0.11:5000",
                "secondarySourceIp": "10.0.1.7",
            }]),
        ),
        (
            "a secondary URL with no secondary address",
            json!([{ "url": "udp://239.0.0.2:5000", "secondaryUrl": "udp://239.0.0.12:5000" }]),
        ),
        (
            "a primary stream alone",
            json!([{ "url": "udp://239.0.0.3:5000", "sourceIp": "10.0.0.9" }]),
        ),
        (
            "two sources that differ from each other",
            json!([
                {
                    "url": "udp://239.0.0.4:5000",
                    "secondaryUrl": "udp://239.0.0.14:5000",
                    "secondarySourceIp": "10.0.1.4",
                },
                { "url": "udp://239.0.0.5:5000", "sourceIp": "10.0.0.5" },
            ]),
        ),
    ];

    for (case, sources) in table {
        let router = medialive();
        let body = resolved_input_body(
            &router,
            json!({
                "name": format!("multicast-{}", case.replace(' ', "-")),
                "type": "MULTICAST",
                MULTICAST: { "sources": sources.clone() },
            }),
        )
        .await;
        let (status, response) = call(&router, "POST", "/prod/inputs", Some(body)).await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateInput: expected 201, got {status}: {response}"
        );
        let created = response["input"].clone();
        let expected = json!({ "sources": sources.clone() });
        assert_eq!(
            member(&created, MULTICAST),
            expected,
            "case {case:?}: expected CreateInput to report the stored multicast sources"
        );

        let id = created["id"].as_str().unwrap_or_default().to_string();
        let (status, described) = call(&router, "GET", &format!("/prod/inputs/{id}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeInput: expected 200, got {status}: {described}"
        );
        assert_eq!(
            member(&described, MULTICAST),
            expected,
            "case {case:?}: expected DescribeInput to report the stored multicast sources"
        );

        // The update stores the sources it names, secondary members included, and
        // reports exactly those.
        let rewritten = json!([{
            "url": "udp://239.9.9.9:5000",
            "sourceIp": "10.9.9.9",
            "secondaryUrl": "udp://239.9.9.19:5000",
            "secondarySourceIp": "10.9.9.19",
        }]);
        let (status, updated) = call(
            &router,
            "PUT",
            &format!("/prod/inputs/{id}"),
            Some(json!({ MULTICAST: { "sources": rewritten.clone() } })),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: UpdateInput: expected 200, got {status}: {updated}"
        );
        let expected = json!({ "sources": rewritten });
        assert_eq!(
            member(&updated["input"], MULTICAST),
            expected,
            "case {case:?}: expected UpdateInput to report the multicast sources it stored"
        );
        let (status, described) = call(&router, "GET", &format!("/prod/inputs/{id}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeInput after the update: got {status}: {described}"
        );
        assert_eq!(
            member(&described, MULTICAST),
            expected,
            "case {case:?}: expected DescribeInput to report the rewritten multicast sources"
        );
    }
}
