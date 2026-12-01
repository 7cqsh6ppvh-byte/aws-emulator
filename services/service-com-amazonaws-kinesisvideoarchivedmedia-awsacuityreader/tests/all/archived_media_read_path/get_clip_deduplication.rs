// SPDX-License-Identifier: CC0-1.0

//! The producer-timestamp deduplication `GetClip`'s own fragment selector
//! documents, read back out of the MP4 the operation downloads.
//!
//! `ClipFragmentSelector`
//! (`smithy_query(query="doc",shape="ClipFragmentSelector")`) states the rule in
//! the words the two streaming-session selectors state it in: "Fragments that
//! have duplicate producer timestamps are deduplicated... If some fragments are
//! ingested within the same time range and very different points in time, only
//! the oldest ingested collection of fragments are returned." So a clip over a
//! range holding several fragments on one producer timestamp carries the frames
//! of the OLDEST INGESTED of them and none of the duplicates ingested after it,
//! while a clip selected on SERVER timestamps carries every fragment: a server
//! timestamp is the instant the service received the fragment, which identifies
//! it.
//!
//! The samples are read back through the same maintained MP4 reader the rest of
//! this suite reads a clip with, so what is asserted is what a client's demuxer
//! sees.

use super::{
    assert_is_mp4, clip_track, media_units, seeded, Harness, T0_SECS,
};
use crate::get_dash_streaming_session_url::seed_fragments;
use service_com_amazonaws_kinesisvideoarchivedmedia_awsacuityreader::state::from_epoch_millis;
use std::time::SystemTime;

/// The stream each row ingests its own archive into.
const STREAM: &str = "clip-shared-timestamp-stream";

/// One archive a row ingests, in INGESTION order: the fragment's index (its
/// number rises with it, as a fragment number does), its producer timestamp and
/// its server timestamp, both as offsets in SECONDS from [`T0_SECS`].
type ClipArchive = &'static [(u64, i64, i64)];

/// One row: an archive, the `FragmentSelectorType` the clip's selector reads,
/// and the fragment indices whose frames the clip must carry, in order.
struct ClipRow {
    case: &'static str,
    archive: ClipArchive,
    selector_type: &'static str,
    expected: &'static [u64],
}

/// `archive` ingested into [`STREAM`] of a fresh emulator.
fn seeded_with(archive: ClipArchive) -> Harness {
    let harness = seeded();
    let fragments: Vec<(u64, SystemTime, SystemTime, u64)> = archive
        .iter()
        .copied()
        .map(|(index, producer_secs, server_secs)| {
            (
                index,
                from_epoch_millis((T0_SECS + producer_secs) * 1000),
                from_epoch_millis((T0_SECS + server_secs) * 1000),
                1000,
            )
        })
        .collect();
    seed_fragments(&harness, STREAM, &fragments);
    harness
}

/// RULE: a clip over a range in which several fragments carry one producer
/// timestamp carries the frames of the oldest INGESTED of them — the smallest
/// fragment number — and none of the duplicates ingested after it; a clip
/// selected on server timestamps carries every fragment of the range.
///
/// The rows differ along what the rule generalises over: how many fragments
/// share one producer timestamp (two, three, none), how far apart the duplicates
/// were ingested, how many groups the archive holds, and which timestamp the
/// selector reads.
#[tokio::test]
async fn a_clip_carries_the_oldest_ingested_of_each_duplicate_producer_timestamp() {
    // A pair on one producer timestamp, then a fragment of its own.
    let pair: ClipArchive = &[(10, 100, 700), (11, 100, 710), (12, 101, 720)];
    // A trio, with a lone fragment after it.
    let trio: ClipArchive = &[
        (20, 200, 800),
        (21, 200, 801),
        (22, 200, 802),
        (23, 201, 803),
    ];
    // Duplicates ingested at "very different points in time", with another
    // fragment's timestamp between them.
    let far_apart: ClipArchive = &[(30, 300, 900), (31, 301, 901), (32, 300, 1500)];

    let rows: &[ClipRow] = &[
        ClipRow {
            case: "a pair on one producer timestamp",
            archive: pair,
            selector_type: "PRODUCER_TIMESTAMP",
            expected: &[10, 12],
        },
        ClipRow {
            case: "that pair selected on server timestamps",
            archive: pair,
            selector_type: "SERVER_TIMESTAMP",
            expected: &[10, 11, 12],
        },
        ClipRow {
            case: "a trio on one producer timestamp",
            archive: trio,
            selector_type: "PRODUCER_TIMESTAMP",
            expected: &[20, 23],
        },
        ClipRow {
            case: "duplicates ingested far apart",
            archive: far_apart,
            selector_type: "PRODUCER_TIMESTAMP",
            expected: &[30, 31],
        },
        ClipRow {
            case: "those duplicates selected on server timestamps",
            archive: far_apart,
            selector_type: "SERVER_TIMESTAMP",
            expected: &[30, 31, 32],
        },
    ];

    for row in rows {
        let harness = seeded_with(row.archive);
        // The range covers every timestamp the row's selector reads, so what the
        // clip leaves out is left out by the deduplication alone.
        let read = |(_, producer_secs, server_secs): (u64, i64, i64)| {
            if row.selector_type == "PRODUCER_TIMESTAMP" {
                producer_secs
            } else {
                server_secs
            }
        };
        let offsets: Vec<i64> = row.archive.iter().copied().map(read).collect();
        let start = offsets.iter().copied().min().unwrap_or_default() - 1;
        let end = offsets.iter().copied().max().unwrap_or_default() + 1;
        let body = serde_json::json!({
            "StreamName": STREAM,
            "ClipFragmentSelector": {
                "FragmentSelectorType": row.selector_type,
                "TimestampRange": {
                    "StartTimestamp": T0_SECS + start,
                    "EndTimestamp": T0_SECS + end,
                },
            },
        });
        let response = harness.post("/getClip", &body).await;
        assert_eq!(
            response.status().as_u16(),
            200,
            "case {}: expected HTTP 200, got {} with body {:?}",
            row.case,
            response.status(),
            String::from_utf8_lossy(response.body())
        );
        assert_is_mp4(row.case, response.body());
        let expected: Vec<Vec<u8>> = row
            .expected
            .iter()
            .copied()
            .flat_map(media_units)
            .collect();
        let track = clip_track(row.case, response.body());
        assert_eq!(
            track.samples, expected,
            "case {}: expected the access units of the fragments {:?} as the clip's samples, \
             got {} samples",
            row.case,
            row.expected,
            track.samples.len()
        );
    }
}
