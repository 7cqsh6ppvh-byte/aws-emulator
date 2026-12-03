// SPDX-License-Identifier: CC0-1.0

//! The RESOLUTION a timestamp a request carries is read at, end to end over HTTP.
//!
//! These protocols carry a timestamp as epoch SECONDS with a fractional part, while
//! this archive stamps a fragment — and reports an instant back — at the
//! MILLISECOND. A decimal fraction of a second is not a binary fraction, so the
//! double a wire timestamp travels in sits a fraction of a microsecond either side
//! of the millisecond the caller wrote (`…000.484` arrives as `…000.48399996…`):
//! the millisecond a bound names is therefore the NEAREST one, never the one below
//! it.
//!
//! One conversion decides that for every reader of this plane, so this suite pins
//! the rule where it is OBSERVABLE: on both bounds of the window `GetImages`
//! samples (the instants it reports back), and on both bounds of the timestamp
//! range `ListFragments` selects on (which archived fragments the range holds).
//!
//! The harness is `archived_media_read_path`'s — the real `MultiServiceRouter` with
//! this one service registered — with this suite's own stream seeded into the same
//! engine through the service's state API, stamped at milliseconds INSIDE a second
//! so a bound that lost a millisecond would select, or report, something else.

use service_com_amazonaws_kinesisvideoarchivedmedia_awsacuityreader as archived_media;

use archived_media::state::{
    from_epoch_millis, service_state, ArchivedStream, StoredFragment,
};

use crate::archived_media_read_path::{
    body_json, fragment_number, media, register_stream, seeded, with_members, Harness, T0_SECS,
};

/// The region this suite's stream is created in.
const REGION: &str = "us-east-1";

/// The stream this suite seeds: its own, so no other suite's archive answers here.
const STREAM: &str = "wire-timestamp-stream";

/// How far each seeded fragment's server timestamp sits from its producer timestamp,
/// in milliseconds, so a range read on one field cannot pass by accident when the
/// other was meant.
const SERVER_OFFSET_MILLIS: i64 = 60_000;

/// How long each seeded fragment plays, in milliseconds. Long enough that one
/// fragment covers every instant any window below samples, so an image is generated
/// for each of them and the assertion is about WHICH instants were sampled.
const FRAGMENT_DURATION_MILLIS: u64 = 3_000;

/// Where inside the second [`T0_SECS`] names each seeded fragment is stamped, in
/// milliseconds: a whole second, then three milliseconds INSIDE it — one that is a
/// short decimal, one whose decimal form no double holds exactly, and the last
/// millisecond of the second.
const FRAGMENT_MILLIS: [i64; 4] = [0, 100, 484, 999];

/// The epoch milliseconds the `index`-th seeded fragment's producer timestamp names.
fn producer_millis(index: usize) -> i64 {
    T0_SECS * 1000 + FRAGMENT_MILLIS[index]
}

/// The epoch seconds a bound `offset_millis` into the second [`T0_SECS`] names, as a
/// client sends it: a number of seconds with a fractional part.
fn wire_seconds(offset_millis: i64) -> f64 {
    T0_SECS as f64 + offset_millis as f64 / 1000.0
}

/// The harness of `archived_media_read_path`, with this suite's stream seeded into
/// the same engine: four fragments of real archived media, stamped at the
/// milliseconds [`FRAGMENT_MILLIS`] names.
fn harness() -> Harness {
    let harness = seeded();
    {
        let state = service_state(&*harness.engine).expect("the service store");
        let mut state = state.lock();
        let archived = ArchivedStream::new(
            STREAM,
            REGION,
            from_epoch_millis(T0_SECS * 1000),
            24,
        );
        register_stream(&harness.engine, &archived);
        state.put_stream(archived);
        for index in 0..FRAGMENT_MILLIS.len() {
            let at = producer_millis(index);
            let ordinal = u64::try_from(index).expect("a small index");
            assert!(
                state.append_fragment(
                    STREAM,
                    StoredFragment::new(
                        fragment_number(ordinal),
                        from_epoch_millis(at),
                        from_epoch_millis(at + SERVER_OFFSET_MILLIS),
                        FRAGMENT_DURATION_MILLIS,
                        // Every fragment archives the SAME media — the fixture's
                        // opening coded pictures, which decode on their own — because
                        // what this suite asserts is which instants were selected and
                        // reported, never which picture came back.
                        media(0),
                    ),
                ),
                "case seed fragment {index}: the seeded stream must exist"
            );
        }
    }
    harness
}

/// The epoch milliseconds a timestamp member of a response names, read the way a
/// client reads a timestamp these protocols carry as epoch seconds with a fraction.
fn reported_millis(value: &serde_json::Value) -> i64 {
    (value.as_f64().unwrap_or_default() * 1000.0).round() as i64
}

/// One row of the range table: the case, the timestamp field the range is read on,
/// its two bounds as milliseconds into the second [`T0_SECS`], and the seeded
/// fragments it selects, by their index in [`FRAGMENT_MILLIS`].
struct RangeRow {
    case: &'static str,
    field: &'static str,
    start_millis: i64,
    end_millis: i64,
    selected: &'static [usize],
}

/// RULE: the bounds of a timestamp range select on the millisecond they NAME, at
/// both ends inclusively, so a fragment stamped exactly at a bound is selected and
/// one a millisecond outside it is not.
///
/// The rows differ along what the rule generalises over: which end of the range
/// carries the sub-second part, whether that end falls exactly on a fragment's own
/// stamp or a millisecond either side of it, how wide the range is (down to the
/// single millisecond), which of the two timestamp fields it is read on, and a
/// control row whose bounds carry no sub-second part at all.
#[tokio::test]
async fn a_range_bound_selects_fragments_at_the_millisecond_it_names() {
    let harness = harness();
    let rows: [RangeRow; 9] = [
        RangeRow {
            case: "both bounds on a fragment's own stamp",
            field: "PRODUCER_TIMESTAMP",
            start_millis: 0,
            end_millis: 999,
            selected: &[0, 1, 2, 3],
        },
        RangeRow {
            case: "an end exactly on a fragment's stamp",
            field: "PRODUCER_TIMESTAMP",
            start_millis: 0,
            end_millis: 484,
            selected: &[0, 1, 2],
        },
        RangeRow {
            case: "an end one millisecond before that stamp",
            field: "PRODUCER_TIMESTAMP",
            start_millis: 0,
            end_millis: 483,
            selected: &[0, 1],
        },
        RangeRow {
            case: "a start exactly on a fragment's stamp",
            field: "PRODUCER_TIMESTAMP",
            start_millis: 484,
            end_millis: 2_000,
            selected: &[2, 3],
        },
        RangeRow {
            case: "a start one millisecond past that stamp",
            field: "PRODUCER_TIMESTAMP",
            start_millis: 485,
            end_millis: 2_000,
            selected: &[3],
        },
        RangeRow {
            case: "a single millisecond on a fragment's stamp",
            field: "PRODUCER_TIMESTAMP",
            start_millis: 999,
            end_millis: 999,
            selected: &[3],
        },
        RangeRow {
            case: "a single millisecond beside one",
            field: "PRODUCER_TIMESTAMP",
            start_millis: 998,
            end_millis: 998,
            selected: &[],
        },
        RangeRow {
            case: "the other timestamp field",
            field: "SERVER_TIMESTAMP",
            start_millis: SERVER_OFFSET_MILLIS + 484,
            end_millis: SERVER_OFFSET_MILLIS + 999,
            selected: &[2, 3],
        },
        RangeRow {
            case: "bounds with no sub-second part at all",
            field: "PRODUCER_TIMESTAMP",
            start_millis: 0,
            end_millis: 1_000,
            selected: &[0, 1, 2, 3],
        },
    ];

    for RangeRow {
        case,
        field,
        start_millis,
        end_millis,
        selected,
    } in rows
    {
        let body = serde_json::json!({
            "StreamName": STREAM,
            "FragmentSelector": {
                "FragmentSelectorType": field,
                "TimestampRange": {
                    "StartTimestamp": wire_seconds(start_millis),
                    "EndTimestamp": wire_seconds(end_millis),
                },
            },
        });
        let response = harness.post("/listFragments", &body).await;
        assert_eq!(
            response.status().as_u16(),
            200,
            "case {case:?}: expected HTTP 200, got {} with body {:?}",
            response.status(),
            String::from_utf8_lossy(response.body())
        );
        let listed = body_json(&response);
        let fragments = listed["Fragments"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let numbers: Vec<String> = fragments
            .iter()
            .map(|fragment| {
                fragment["FragmentNumber"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        let wanted: Vec<String> = selected
            .iter()
            .map(|&index| fragment_number(u64::try_from(index).expect("a small index")))
            .collect();
        assert_eq!(
            numbers, wanted,
            "case {case:?}: expected fragments {wanted:?}, got {numbers:?}"
        );
        // Each selected fragment reports the very millisecond it is archived at, so
        // the resolution the bounds were read at is the resolution the answer
        // carries back.
        let stamps: Vec<i64> = fragments
            .iter()
            .map(|fragment| reported_millis(&fragment["ProducerTimestamp"]))
            .collect();
        let wanted_stamps: Vec<i64> = selected
            .iter()
            .map(|&index| producer_millis(index))
            .collect();
        assert_eq!(
            stamps, wanted_stamps,
            "case {case:?}: expected the archived producer timestamps {wanted_stamps:?}, got \
             {stamps:?}"
        );
    }
}

/// One row of the sampled-window table: the case, the window's two bounds as
/// milliseconds into the second [`T0_SECS`], the sampling interval the request names,
/// and the instants the window is sampled at, as milliseconds into that same second.
struct WindowRow {
    case: &'static str,
    start_millis: i64,
    end_millis: i64,
    interval: Option<i64>,
    instants: &'static [i64],
}

/// RULE: the instants a window is sampled at run from the millisecond its start
/// NAMES, one per sampling interval, up to and including its end, so every
/// `Image$TimeStamp` reported back is the instant the request asked for.
///
/// The rows differ along what the rule generalises over: whether the sub-second part
/// sits on the start, on the end or on both, whether the end falls exactly on a
/// sampled instant or a millisecond before one, which sampling interval the walk
/// takes (`SamplingInterval` — "The minimum value that can be provided is 200 ms (5
/// images per second)"), a window that names no interval at all, and a control row
/// whose bounds carry no sub-second part.
#[tokio::test]
async fn a_sampled_window_runs_from_the_millisecond_its_bounds_name() {
    let harness = harness();
    let rows: [WindowRow; 6] = [
        WindowRow {
            case: "both bounds on a sub-second millisecond",
            start_millis: 484,
            end_millis: 1_210,
            interval: Some(242),
            instants: &[484, 726, 968, 1_210],
        },
        WindowRow {
            case: "an end exactly on the last sampled instant",
            start_millis: 100,
            end_millis: 700,
            interval: Some(300),
            instants: &[100, 400, 700],
        },
        WindowRow {
            case: "an end one millisecond before that instant",
            start_millis: 100,
            end_millis: 699,
            interval: Some(300),
            instants: &[100, 400],
        },
        WindowRow {
            case: "the last millisecond of the second on both bounds",
            start_millis: 999,
            end_millis: 1_999,
            interval: Some(1_000),
            instants: &[999, 1_999],
        },
        WindowRow {
            case: "bounds with no sub-second part at all",
            start_millis: 0,
            end_millis: 1_000,
            interval: Some(500),
            instants: &[0, 500, 1_000],
        },
        WindowRow {
            case: "no sampling interval at all",
            start_millis: 333,
            end_millis: 1_000,
            interval: None,
            instants: &[333],
        },
    ];

    for WindowRow {
        case,
        start_millis,
        end_millis,
        interval,
        instants,
    } in rows
    {
        let mut body = serde_json::json!({
            "StreamName": STREAM,
            "ImageSelectorType": "PRODUCER_TIMESTAMP",
            "StartTimestamp": wire_seconds(start_millis),
            "EndTimestamp": wire_seconds(end_millis),
            "Format": "JPEG",
        });
        if let Some(interval) = interval {
            body = with_members(&body, &serde_json::json!({ "SamplingInterval": interval }));
        }
        let response = harness.post("/getImages", &body).await;
        assert_eq!(
            response.status().as_u16(),
            200,
            "case {case:?}: expected HTTP 200, got {} with body {:?}",
            response.status(),
            String::from_utf8_lossy(response.body())
        );
        let images = body_json(&response)["Images"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let stamps: Vec<i64> = images
            .iter()
            .map(|image| reported_millis(&image["TimeStamp"]))
            .collect();
        let wanted: Vec<i64> = instants
            .iter()
            .map(|&offset| T0_SECS * 1000 + offset)
            .collect();
        assert_eq!(
            stamps, wanted,
            "case {case:?}: expected the instants the request named {wanted:?}, got {stamps:?}"
        );
        // Every one of those instants is covered by the seeded archive, so each
        // image is really generated rather than reported absent: the stamps above
        // are the instants images were read FOR.
        assert!(
            images.iter().all(|image| image["Error"].is_null()
                && image["ImageContent"]
                    .as_str()
                    .is_some_and(|content| !content.is_empty())),
            "case {case:?}: expected an image generated for every instant, got {images:?}"
        );
    }
}
