// SPDX-License-Identifier: CC0-1.0

//! Whether an AWS SDK CLIENT reaches the service of a just-accepted segment by
//! walking the service map the way its own paginator walks it.
//!
//! The suites beside this one read `GetServiceGraph` by posting the request body
//! themselves. A client does not: it hands the window to the SDK as a modelled
//! `Timestamp`, lets the SDK serialize it, and lets the SDK's paginator decide
//! when the walk over `Services` is finished from the `NextToken` each answer
//! carries (`smithy_query(query="operation",operation="GetServiceGraph")` models
//! the read `@paginated` with `inputToken`/`outputToken` `NextToken` and `items`
//! `Services`). So this suite drives the ingest and the read through
//! `service_common::xray_segments`' in-process X-Ray client — the one
//! construction every emulated producer of segments already uses — and asserts
//! the rule over that whole path:
//!
//! * a service whose segment `PutTraceSegments` accepted is a node of every
//!   window holding that segment's recorded instant, reachable by a client that
//!   walks the map to the end, from the FIRST read after the ingest answered and
//!   on every later read of the same window; and
//! * the walk ENDS: the tokens a map of several pages issues advance, so a
//!   client's paginator stops by itself rather than asking forever — a walk that
//!   does not stop reports no map at all, however complete the nodes on it are.
//!
//! Beside them the separation of the two ingest pipelines: `PutTelemetryRecords`
//! uploads a reporting source's counters, so no spelling of that source —
//! `EC2InstanceId`, `Hostname`, `ResourceARN` — is ever a node `Name` or one of
//! a node's `Names` aliases on such a walk.
//!
//! The rows differ along what the rule generalises over: how many services share
//! the window (one, more than a page carries, a handful), where the probe's own
//! name sorts among them (alone, after every one of them, before every one of
//! them), and how far back inside the window its segment was recorded (a second
//! and a half, half a minute, nine minutes), plus — in the second test — how
//! large the map is relative to one page (empty, part of a page, two pages,
//! several).

use std::collections::BTreeSet;

use aws_smithy_types::DateTime;
use serde_json::json;

use service_com_amazonaws_xray_awsxray::ops::get_service_graph::SERVICE_GRAPH_PAGE_SIZE;

use crate::xray_wire::{root_document, trace_id, Xray, DEFAULT_REGION};

/// Now, in seconds of epoch time: every probe records traffic just before it, so
/// the window asked about names an interval of recorded traffic.
fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64())
}

/// More pages than the map of any window these cases build is cut into, so a
/// walk whose tokens do not advance fails its case instead of running forever.
const MAX_PAGES: usize = 50;

/// How many times each case re-walks the SAME window after the first walk: a
/// client that has discovered a topology keeps watching it, and what it watches
/// for is that the map does not change under it.
const REWALKS: usize = 3;

/// What one walk of a window read: every name its nodes reported, and how many
/// pages and nodes the walk took to read them.
#[derive(Debug, PartialEq, Eq)]
struct Walk {
    /// Each node's `Name` and every entry of its `Names` alias list — what a
    /// client looks its own service up by.
    names: BTreeSet<String>,
    nodes: usize,
}

/// Walk the map of `[start, end)` as an AWS SDK client walks it: the window
/// handed over as a modelled `Timestamp`, the pages followed by the SDK's own
/// paginator until it stops.
///
/// The client is built per walk from the emulator's in-process transport, which
/// is how an emulated caller of X-Ray reaches it
/// (`service_common::xray_segments::xray_client_through`), so no socket is
/// opened. Fails the case when a page is refused or when the walk does not stop.
async fn sdk_walk(case: &str, xray: &Xray, start: f64, end: f64) -> Walk {
    let callback = xray.callback();
    let client = service_common::xray_segments::xray_client_through(&callback, DEFAULT_REGION);
    let mut pages = client
        .get_service_graph()
        .start_time(DateTime::from_secs_f64(start))
        .end_time(DateTime::from_secs_f64(end))
        .into_paginator()
        .send();

    let mut walk = Walk {
        names: BTreeSet::new(),
        nodes: 0,
    };
    let mut read = 0usize;
    while let Some(page) = pages.next().await {
        let page = page.unwrap_or_else(|error| {
            panic!("case {case:?}: every page of the map must be answered, got {error:?}")
        });
        for service in page.services() {
            walk.nodes += 1;
            if let Some(name) = service.name() {
                walk.names.insert(name.to_string());
            }
            for alias in service.names() {
                walk.names.insert(alias.clone());
            }
        }
        read += 1;
        assert!(
            read <= MAX_PAGES,
            "case {case:?}: a client's walk of this window must stop; it is still asking after \
             {read} pages carrying {} nodes",
            walk.nodes
        );
    }
    walk
}

/// Submit `documents` through the SDK client and require that the ingest
/// accepted every one of them, which is what each case reads the map after.
async fn accept_segments(case: &str, xray: &Xray, documents: Vec<String>) {
    let callback = xray.callback();
    let client = service_common::xray_segments::xray_client_through(&callback, DEFAULT_REGION);
    let answered = client
        .put_trace_segments()
        .set_trace_segment_documents(Some(documents))
        .send()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the ingest must answer, got {error:?}"));
    assert!(
        answered.unprocessed_trace_segments().is_empty(),
        "case {case:?}: every submitted document must be accepted, got {:?}",
        answered.unprocessed_trace_segments()
    );
}

/// Upload one telemetry batch from the reporting source `source` names — one
/// entry per reporter member the request carries, which is how the X-Ray daemon
/// identifies itself.
///
/// Sent as the request body rather than through the SDK: a `TelemetryRecord` is
/// a modelled structure of this service's own API, and what the case needs is
/// the upload, which is the same request either way.
async fn put_telemetry(case: &str, xray: &Xray, source: &[(&str, &str)], at: f64) {
    let mut body = json!({
        "TelemetryRecords": [{
            "Timestamp": at,
            "SegmentsReceivedCount": 5,
            "SegmentsSentCount": 5,
            "SegmentsSpilloverCount": 0,
            "SegmentsRejectedCount": 0,
        }],
    });
    for (member, value) in source {
        body[*member] = json!(value);
    }
    let answer = xray.call("/TelemetryRecords", &body).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the telemetry upload from {source:?} must be accepted, got {answer:?}"
    );
}

/// The reporting sources every case uploads from, one row per spelling of a
/// source's identity, and the values that only ever identified one.
fn telemetry_sources() -> Vec<Vec<(&'static str, &'static str)>> {
    vec![
        vec![("Hostname", "sdk-telonly-host")],
        vec![("EC2InstanceId", "i-0123456789abcdef0")],
        vec![
            ("EC2InstanceId", "i-00000000000000007"),
            ("Hostname", "sdk-telonly-every-member"),
            ("ResourceARN", "*"),
        ],
    ]
}

/// The values those uploads identified a reporting source by: none of them is
/// traced traffic, so none is ever a node of any map.
const TELEMETRY_ONLY_VALUES: [&str; 5] = [
    "sdk-telonly-host",
    "i-0123456789abcdef0",
    "i-00000000000000007",
    "sdk-telonly-every-member",
    "*",
];

/// One row of the table: how crowded the window is, what the probe's service is
/// called, and how far back inside the window its segment was recorded.
struct Row {
    case: &'static str,
    /// How many OTHER services reported a segment in the same window.
    crowd: usize,
    /// The probe's own service name, which is the node name the walk owes.
    probe: &'static str,
    /// How long before the walk the probe's segment was recorded, in seconds.
    recorded_ago: f64,
}

#[tokio::test]
async fn an_sdk_clients_walk_of_the_map_reaches_a_just_accepted_segments_service() {
    let rows: Vec<Row> = vec![
        Row {
            case: "the only service in the window",
            crowd: 0,
            probe: "sdk-probe-solo",
            recorded_ago: 1.5,
        },
        Row {
            // More nodes than one page carries, so the walk only reaches the
            // probe by following the tokens the pages issue.
            case: "more services than a page carries, the probe sorting LAST",
            crowd: SERVICE_GRAPH_PAGE_SIZE + 7,
            probe: "zzz-sdk-probe-last",
            recorded_ago: 1.5,
        },
        Row {
            case: "more services than a page carries, the probe sorting FIRST",
            crowd: SERVICE_GRAPH_PAGE_SIZE + 7,
            probe: "aaa-sdk-probe-first",
            recorded_ago: 30.0,
        },
        Row {
            case: "a handful of services, the probe recorded minutes back",
            crowd: 4,
            probe: "sdk-probe-minutes-back",
            recorded_ago: 540.0,
        },
    ];

    for Row {
        case,
        crowd,
        probe,
        recorded_ago,
    } in rows
    {
        let xray = Xray::new();
        let base = now();
        let trace = trace_id(970);

        // The services that share the window, named so they sort between the
        // probe names above — which is what puts a probe at either end of the
        // map a walk reads.
        let mut documents: Vec<String> = Vec::with_capacity(crowd + 1);
        for index in 0..crowd {
            let at = base - 1.5;
            documents.push(
                root_document(
                    &format!("{:016x}", index + 1),
                    &trace,
                    &format!("sdk-shares-window-{index:04}"),
                    at,
                    Some(at + 0.4),
                )
                .to_string(),
            );
        }
        let at = base - recorded_ago;
        let mut probe_document = root_document(
            &format!("{:016x}", crowd + 1),
            &trace,
            probe,
            at,
            Some(at + 0.9),
        );
        probe_document["http"] = json!({
            "request": {"method": "GET", "url": "https://example.invalid/traced"},
            "response": {"status": 200},
        });
        documents.push(probe_document.to_string());

        // A daemon that only uploads counters reports no traced service, so its
        // identity must be on no map — this very first walk included.
        for source in &telemetry_sources() {
            put_telemetry(case, &xray, source, base - 1.0).await;
        }
        accept_segments(case, &xray, documents).await;

        // The window a client polls with just after submitting.
        let start = base - 600.0;
        let end = base + 300.0;
        let first = sdk_walk(case, &xray, start, end).await;
        assert!(
            first.names.contains(probe),
            "case {case:?}: the FIRST walk after the ingest must reach the accepted segment's \
             service; it read {} nodes and not {probe:?}",
            first.nodes
        );
        for host in TELEMETRY_ONLY_VALUES {
            assert!(
                !first.names.contains(host),
                "case {case:?}: a telemetry-only reporting source must never be a node, expected \
                 {host:?} absent, got {:?}",
                first.names
            );
        }

        // What a client watching the topology does next: the same window again,
        // with nothing else happening — the map must not change under it.
        for round in 1..=REWALKS {
            let again = sdk_walk(case, &xray, start, end).await;
            assert_eq!(
                again, first,
                "case {case:?}: walk {round} of the same window must read the map its first walk \
                 did, got {} nodes instead of {}",
                again.nodes, first.nodes
            );
        }
    }
}

#[tokio::test]
async fn a_clients_walk_of_a_map_of_many_pages_stops_by_itself() {
    // The termination half of the rule, read along the SIZE of the map: the
    // tokens the pages issue advance, so the SDK's paginator reads every node
    // exactly once and then stops — whatever the map's size relative to a page.
    //
    // (case, how many services reported a segment in the window)
    let rows: [(&str, usize); 4] = [
        ("an empty map", 0),
        ("a map under one page", SERVICE_GRAPH_PAGE_SIZE / 4),
        ("a map of two pages", SERVICE_GRAPH_PAGE_SIZE),
        ("a map of several pages", SERVICE_GRAPH_PAGE_SIZE * 2 + 3),
    ];

    for (case, reporting) in rows {
        let xray = Xray::new();
        let base = now();
        let trace = trace_id(971);
        let at = base - 1.5;

        if reporting > 0 {
            let documents: Vec<String> = (0..reporting)
                .map(|index| {
                    root_document(
                        &format!("{:016x}", index + 1),
                        &trace,
                        &format!("sdk-pages-{index:04}"),
                        at,
                        Some(at + 0.3),
                    )
                    .to_string()
                })
                .collect();
            accept_segments(case, &xray, documents).await;
        }

        let walk = sdk_walk(case, &xray, base - 600.0, base + 300.0).await;
        // Each reporting service is a node, and the clients that called it are
        // the one `client` node the model documents beside it, carrying that
        // service's own name — so a walk reads two nodes per service and one
        // name.
        assert_eq!(
            walk.names.len(),
            reporting,
            "case {case:?}: a walk must read every reporting service's name exactly once, got \
             {:?}",
            walk.names
        );
        assert_eq!(
            walk.nodes,
            reporting * 2,
            "case {case:?}: a walk must read each node of the map once, got {} for {reporting} \
             reporting service(s)",
            walk.nodes
        );
    }
}
