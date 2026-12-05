// SPDX-License-Identifier: CC0-1.0

//! How a `@paginated` listing refuses a `maxResults` it cannot serve a page for.
//!
//! Every call goes through the production path: the service is mounted in the real
//! `MultiServiceRouter` by the harness [`crate::virtual_cluster_job_run_loop::Emr`] and
//! driven with restJson1 HTTP requests, so routing, deserialization, constraint
//! validation, the handler and serialization all run exactly as they do for an AWS SDK
//! client.
//!
//! `maxResults` carries no `@range` in the model (smithy_query: operation `ListJobRuns`,
//! member `maxResults` -> `JavaInteger`, `@httpQuery("maxResults")`), so the page-size
//! window is the service's own and the service is what refuses a value outside it. The
//! rule under test: a page size the listing cannot serve is refused with HTTP 400 and the
//! modelled `ValidationException`, whose `message` is ONE sentence of FIXED text — it
//! states that the supplied `maxResults` is not a valid value, and interpolates neither the
//! value the request carried nor any bound.
//!
//! The table spans the class two ways: every one of the service's five paginated listings,
//! and a range of out-of-range page sizes (a value the recorded divergence never cited
//! among them, and the most negative value a 32-bit integer carries). A second table pins
//! the other side of the window: a page size the listing does serve still answers 200 and
//! still bounds the page.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use service_com_amazonaws_emrcontainers_awschicagowebservice::state;

use crate::managed_endpoint_listing::{create_endpoint, endpoint_body};
use crate::virtual_cluster_job_run_loop::{field, text, Answer, Emr};
use crate::virtual_cluster_scheduler_status::run_id;

/// The page sizes no listing can serve: the smallest page is one row, so every value below
/// one names a page that is not a page. `0` and `-3` are the values the recorded refusals
/// carried; `-1`, `-7_000` and `i32::MIN` (the most negative value a `JavaInteger` carries)
/// are not, so a wording that came from one recording rather than from the rule fails here.
const UNSERVABLE_PAGE_SIZES: [i32; 5] = [0, -1, -3, -7_000, i32::MIN];

/// Page sizes a listing does serve: one row at a time, a page bigger than anything stored,
/// and the largest a 32-bit `maxResults` carries.
const SERVABLE_PAGE_SIZES: [i32; 3] = [1, 3, i32::MAX];

/// One paginated listing under test: where it is served and which output member carries its
/// page.
struct Listing {
    label: &'static str,
    path: String,
    /// The JSON pointer of the output member the page's records come back in.
    member: &'static str,
}

/// A fresh emulator with one record in each of the five paginated collections, and the
/// listings that page them.
async fn fixture() -> (Emr, Vec<Listing>) {
    let emr = Emr::new();
    let cluster = emr.cluster("max-results-refusal", "tok-max-results-cluster").await;
    run_id(&emr, "ListJobRuns", &cluster, "tok-max-results-run").await;
    create_endpoint(
        &emr,
        &cluster,
        endpoint_body(
            "max-results-endpoint",
            "tok-max-results-endpoint",
            "JUPYTER_ENTERPRISE_GATEWAY",
        ),
    )
    .await
    .ok("ListManagedEndpoints");
    emr.send(
        "POST",
        "/jobtemplates",
        Some(json!({
            "name": "max-results-template",
            "clientToken": "tok-max-results-template",
            // `executionRoleArn`, `releaseLabel` and `jobDriver` are all `@required`
            // (smithy_query: shape `JobTemplateData`).
            "jobTemplateData": {
                "executionRoleArn": "arn:aws:iam::000000000000:role/EMRJobRole",
                "releaseLabel": "emr-6.15.0-latest",
                "jobDriver": {"sparkSubmitJobDriver": {"entryPoint": "s3://bucket/page.py"}},
            },
        })),
    )
    .await
    .ok("ListJobTemplates");
    emr.send(
        "POST",
        "/securityconfigurations",
        Some(json!({
            "name": "max-results-config",
            "clientToken": "tok-max-results-config",
            "securityConfigurationData": {},
        })),
    )
    .await
    .ok("ListSecurityConfigurations");

    let listings = vec![
        Listing {
            label: "ListVirtualClusters",
            path: "/virtualclusters".to_string(),
            member: "/virtualClusters",
        },
        Listing {
            label: "ListJobRuns",
            path: format!("/virtualclusters/{cluster}/jobruns"),
            member: "/jobRuns",
        },
        Listing {
            label: "ListJobTemplates",
            path: "/jobtemplates".to_string(),
            member: "/templates",
        },
        Listing {
            label: "ListSecurityConfigurations",
            path: "/securityconfigurations".to_string(),
            member: "/securityConfigurations",
        },
        Listing {
            label: "ListManagedEndpoints",
            path: format!("/virtualclusters/{cluster}/endpoints"),
            member: "/endpoints",
        },
    ];
    (emr, listings)
}

/// One call to a listing at `max_results`.
async fn list_at(emr: &Emr, listing: &Listing, max_results: i32) -> Answer {
    emr.send(
        "GET",
        &format!("{}?maxResults={max_results}", listing.path),
        None,
    )
    .await
}

/// An unservable page size is refused with the modelled `ValidationException` carrying one
/// fixed sentence — the same one for every listing and every out-of-range value, with
/// nothing of the request in it.
#[tokio::test]
async fn an_unservable_max_results_is_refused_with_one_fixed_validation_message() {
    let (emr, listings) = fixture().await;
    let mut wordings: BTreeSet<String> = BTreeSet::new();

    for listing in &listings {
        for page_size in UNSERVABLE_PAGE_SIZES {
            let case = format!("{} at maxResults {page_size}", listing.label);
            let answer = list_at(&emr, listing, page_size).await;
            answer.refused(&case, 400, "ValidationException");
            let reported = text(&answer.body, "/message", &case);
            assert_eq!(
                reported,
                state::INVALID_MAX_RESULTS_MESSAGE,
                "case {case:?}: expected the refusal {:?}, got {reported:?}",
                state::INVALID_MAX_RESULTS_MESSAGE
            );
            // The sentence is fixed text, so the value the request carried is nowhere in
            // it: a caller can read neither the value back nor a bound out of it.
            assert!(
                !reported.contains(&page_size.to_string()),
                "case {case:?}: expected the refusal to echo nothing of the request, got {reported:?}"
            );
            wordings.insert(reported);
        }
    }

    assert_eq!(
        wordings.len(),
        1,
        "case \"every listing and every unservable page size\": expected one wording, got {wordings:?}"
    );
}

/// The other side of the window: a page size the listing serves still answers 200, and
/// still bounds the page it answers with.
#[tokio::test]
async fn a_servable_max_results_still_pages() {
    let (emr, listings) = fixture().await;

    for listing in &listings {
        for page_size in SERVABLE_PAGE_SIZES {
            let case = format!("{} at maxResults {page_size}", listing.label);
            let answer = list_at(&emr, listing, page_size).await;
            let body = answer.ok(&case).clone();
            let page = field(&body, listing.member, &case)
                .as_array()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: {} is not a list: {body}", listing.member)
                })
                .len();
            assert!(
                page >= 1,
                "case {case:?}: expected the stored record reported, got an empty page: {body}"
            );
            let bound = usize::try_from(page_size).expect("a servable page size is positive");
            assert!(
                page <= bound,
                "case {case:?}: expected at most {bound} records in a page, got {page}"
            );
        }
    }
}

/// A listing holding nothing refuses an unservable page size just the same: the page size
/// is a property of the REQUEST, so it is answered before anything is read.
#[tokio::test]
async fn an_empty_listing_refuses_an_unservable_max_results_too() {
    let emr = Emr::new();
    // A well-formed cluster id nothing is stored under: its job-run listing holds no
    // records at all.
    let empty_listing = Listing {
        label: "ListJobRuns on a cluster that holds nothing",
        path: "/virtualclusters/0000000000000000000000000/jobruns".to_string(),
        member: "/jobRuns",
    };

    let served = list_at(&emr, &empty_listing, 1).await;
    let body = served.ok(empty_listing.label).clone();
    let records: &Value = field(&body, empty_listing.member, empty_listing.label);
    assert_eq!(
        records.as_array().map(Vec::len),
        Some(0),
        "case {:?}: expected an empty page, got {body}",
        empty_listing.label
    );

    for page_size in UNSERVABLE_PAGE_SIZES {
        let case = format!("{} at maxResults {page_size}", empty_listing.label);
        let answer = list_at(&emr, &empty_listing, page_size).await;
        answer.refused(&case, 400, "ValidationException");
        let reported = text(&answer.body, "/message", &case);
        assert_eq!(
            reported,
            state::INVALID_MAX_RESULTS_MESSAGE,
            "case {case:?}: expected the refusal {:?}, got {reported:?}",
            state::INVALID_MAX_RESULTS_MESSAGE
        );
    }
}
