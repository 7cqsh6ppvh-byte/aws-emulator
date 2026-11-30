// SPDX-License-Identifier: CC0-1.0

//! The distribution's GEOGRAPHIC RESTRICTION decided AGAIN for every viewer request, over a
//! LAMBDA FUNCTION URL origin, at the address the distribution published.
//!
//! RULE: a distribution's `Restrictions.GeoRestriction` is evaluated per viewer request against
//! the country the edge resolved for that request, so the verdict for one country does not
//! change between requests: every request of a viewer the restriction refuses is answered `403`
//! by CloudFront itself with `X-Cache: Error from cloudfront`, none of the origin's bytes and NO
//! origin request at all, and every request of a viewer it admits is served the origin's answer
//! to THAT request — carrying the parameter that request alone stated, and the country the
//! restriction was evaluated against (`CloudFront-Viewer-Country`, "a two-letter, uppercase
//! country code") — with an origin request made for it.
//!
//! What this suite adds to [`crate::edge_geo_restriction_precedes_the_origin`] (the same
//! admission rule, one request per country) is the half a SINGLE answer cannot carry: that the
//! decision is a function of the request rather than of what happened before it. A client of a
//! real CloudFront reads a distribution as settled by asking REPEATEDLY until the answers agree,
//! so an edge whose verdict drifted between otherwise identical requests — admitting a
//! blocklisted viewer once it had been refused, or refusing an admitted one once it had been
//! served — would leave such a client asking forever. Each repeat here states a parameter of
//! its OWN, which the origin echoes, so an answer replayed from an earlier request (or made up
//! without reaching the origin) is not this request's answer; and each repeat is held to the
//! origin's own `Invocations` series, so "refused before any origin request" and "served from
//! the origin" are read off the service that owns the function.
//!
//! The rows differ along what the rule generalises over: the restriction type (`blacklist`,
//! `whitelist`), whether the viewer's country is one the restriction names, which of several
//! named countries it is, the case the viewer states it in, a viewer that states none at all,
//! and WHICH request of the repeated run it is.
//!
//! How a viewer states where it is: CloudFront resolves a viewer's country from its ADDRESS,
//! through the MaxMind GeoIP databases `GeoRestriction` documents. Every viewer of this emulator
//! dials a loopback address, which is in no country those databases place, so the country is
//! stated on the request itself, in the header CloudFront carries it in — and a viewer that
//! states none is in the country the edge reports for it.
//!
//! The topology, the staging of the function behind the origin and the reader of one answer off
//! the connection are [`crate::edge_lambda_url_origin`]'s; the restriction element and the
//! distribution configuration are [`crate::edge_geo_restriction_precedes_the_origin`]'s, both
//! imported rather than repeated.

use serde_json::Value;

use crate::edge_geo_restriction_precedes_the_origin::{config_xml, restrictions};
use crate::edge_lambda_url_origin::{header_names, Answered, Topology, MISS, OPEN_PATH};

/// The header a viewer states its country in, as CloudFront spells it.
const VIEWER_COUNTRY_HEADER: &str = "cloudfront-viewer-country";

/// `X-Cache` for an answer CloudFront produced itself.
const ERROR: &str = "Error from cloudfront";

/// How many times each row is driven: a client that reads a distribution as settled asks again
/// until several consecutive answers agree, so the rule is held over a RUN of requests rather
/// than one.
const REPEATS: usize = 3;

/// The marker the handler puts in every answer of its own, so an answer that carries it came
/// from the origin and one that does not was produced by CloudFront itself.
const ORIGIN_MARKER: &str = "GEO-REPEAT-ORIGIN-OK";

/// The query-string parameter each request states a value of its own in, which the handler
/// echoes: it is what makes one request's answer distinguishable from another's.
const PARAMETER: &str = "request";

/// The handler behind the function URL: it reports the request it was handed — the method, the
/// query string as it arrived, the country the edge told it and the names of every header that
/// reached it — so what the viewer is served says which request the origin served and what it
/// was told about the viewer. It imports only the standard library, so the report is the
/// handler's own work.
const HANDLER_SOURCE: &str = r#"
import json


def lambda_handler(event, context):
    headers = event.get("headers") or {}
    request = (event.get("requestContext") or {}).get("http") or {}
    return {
        "statusCode": 200,
        "headers": {"content-type": "application/json"},
        "body": json.dumps(
            {
                "marker": "GEO-REPEAT-ORIGIN-OK",
                "method": request.get("method", ""),
                "query": event.get("rawQueryString", ""),
                "country": headers.get("cloudfront-viewer-country", ""),
                "header_names": sorted(headers.keys()),
            }
        ),
    }
"#;

/// One viewer of a distribution the table drives: the country it states (`None` for a viewer
/// that states none) and whether the distribution's restriction refuses it.
struct ViewerRow {
    case: &'static str,
    stated_country: Option<&'static str>,
    refused: bool,
}

/// Drive every row of one table [`REPEATS`] times against ONE deployed distribution over a
/// running function URL, holding every answer of the run — and the origin's own invocation
/// count on each side of it — to the rule.
///
/// `restriction` is the whole `Restrictions` element the distribution carries, and the function
/// behind the origin is staged here, so a table states nothing about the staging.
async fn each_repeated_viewer_of(
    suite: &str,
    function: &str,
    restriction: &str,
    rows: &[ViewerRow],
) {
    let topology = Topology::new();
    let origin = topology
        .public_function_url_host_running(suite, function, HANDLER_SOURCE)
        .await;
    let (id, _arn, edge) = topology
        .created_distribution(suite, &config_xml(function, &origin, restriction))
        .await;
    topology.awaited_deployment(suite, &id).await;

    for row in rows {
        // Every status this row's run was answered: the rule says the verdict for one country
        // is the same on every request, so the run's answers are held to each other too.
        let mut statuses: Vec<u16> = Vec::new();
        for repeat in 1..=REPEATS {
            let case = format!("{} (request {repeat} of {REPEATS})", row.case);
            let case = case.as_str();
            // What THIS request alone states, so the origin's echo of it says the answer was
            // computed for this request rather than replayed from an earlier one.
            let value = format!("{}-{repeat}", row.case.replace(' ', "-"));
            let query = format!("{PARAMETER}={value}");
            let stated: Vec<(&str, &str)> = row
                .stated_country
                .map(|country| vec![(VIEWER_COUNTRY_HEADER, country)])
                .unwrap_or_default();

            // The origin's own count of the invocations it has served, read on each side of
            // this request: whether this request reached the origin is answered by the service
            // that owns the function rather than by what came back.
            let before = topology.invocations(case, function).await;
            let answered = Answered::of_stating(
                case,
                &edge,
                "GET",
                &format!("{OPEN_PATH}?{query}"),
                &stated,
            )
            .await;
            let after = topology.invocations(case, function).await;
            statuses.push(answered.status);

            if row.refused {
                assert_eq!(
                    answered.status, 403,
                    "case {case:?}: expected CloudFront's own 403 for a viewer the restriction \
                     refuses, got {} with {:?}",
                    answered.status, answered.raw
                );
                assert!(
                    answered.reports_cache(ERROR),
                    "case {case:?}: expected the refusal reported as CloudFront's own answer \
                     ({ERROR:?}), got {:?}",
                    answered.raw
                );
                assert!(
                    !answered.body.contains(ORIGIN_MARKER),
                    "case {case:?}: expected none of the origin's bytes in a refusal CloudFront \
                     produced, got {:?}",
                    answered.body
                );
                assert!(
                    !answered.body.contains(&value),
                    "case {case:?}: expected nothing of this request echoed back by the origin \
                     in a refusal made before any origin request, got {:?}",
                    answered.body
                );
                assert_eq!(
                    after, before,
                    "case {case:?}: a viewer the geographic restriction refuses must make no \
                     origin request, but the function's invocations went from {before} to {after}"
                );
                continue;
            }

            assert_eq!(
                answered.status, 200,
                "case {case:?}: expected the origin's own answer through the edge, got {} with \
                 {:?}",
                answered.status, answered.raw
            );
            assert!(
                answered.reports_cache(MISS),
                "case {case:?}: expected an answer the origin produced for this request \
                 ({MISS:?}), got {:?}",
                answered.raw
            );
            assert!(
                after > before,
                "case {case:?}: a viewer the restriction admits must be served from the origin, \
                 but the function's invocations stayed at {before} (now {after})"
            );
            let report: Value = answered.report(case);
            assert_eq!(
                report["marker"].as_str().unwrap_or_default(),
                ORIGIN_MARKER,
                "case {case:?}: expected the function's own bytes through the edge, got {report}"
            );
            // THIS request's own parameter, echoed by the origin: an answer carrying another
            // request's value, or none, is not the answer to this one.
            assert_eq!(
                report["query"].as_str().unwrap_or_default(),
                query,
                "case {case:?}: expected the origin to have served this request's own query \
                 string {query:?}, got {report}"
            );
            assert_eq!(
                report["method"].as_str().unwrap_or_default(),
                "GET",
                "case {case:?}: expected the origin to have served this request's own method, \
                 got {report}"
            );
            // The country the edge TOLD the origin is the one value this request's country has,
            // so it is the country the restriction was evaluated against — a code whichever
            // spelling the viewer stated, or none at all.
            let told = report["country"].as_str().unwrap_or_default().to_string();
            assert!(
                told.len() == 2 && told.chars().all(|letter| letter.is_ascii_uppercase()),
                "case {case:?}: expected the origin to be told a two-letter uppercase country \
                 code, got {told:?} in {report}"
            );
            if let Some(stated) = row.stated_country {
                assert_eq!(
                    told,
                    stated.to_ascii_uppercase(),
                    "case {case:?}: expected the origin to be told the country the edge admitted \
                     this viewer in, got {told:?} in {report}"
                );
            }
            assert!(
                header_names(&report).contains(&VIEWER_COUNTRY_HEADER.to_string()),
                "case {case:?}: expected the origin request to carry the country header the \
                 restriction was evaluated against, got {report}"
            );
        }

        let first = statuses.first().copied().unwrap_or_default();
        assert!(
            statuses.iter().all(|status| *status == first),
            "case {:?}: expected the same verdict on every one of {REPEATS} requests of one \
             viewer, got {statuses:?}",
            row.case
        );
    }
}

/// RULE, over a `blacklist`: the locations it names are the countries CloudFront does not
/// distribute the content in, so EVERY request of a viewer in one of them is refused at the edge
/// with no origin request made at all, while every request of a viewer outside them is served
/// the origin's answer to that request.
#[tokio::test]
async fn a_blocklisted_viewer_is_refused_on_every_request() {
    // The rows differ along whether the viewer's country is one the blocklist names, which of
    // the named ones it is, the case the viewer spells it in, and a viewer that states none.
    let rows: &[ViewerRow] = &[
        ViewerRow {
            case: "a country the blocklist names",
            stated_country: Some("RU"),
            refused: true,
        },
        ViewerRow {
            case: "the last of the countries the blocklist names, stated in lower case",
            stated_country: Some("kp"),
            refused: true,
        },
        ViewerRow {
            case: "a country outside the blocklist",
            stated_country: Some("DE"),
            refused: false,
        },
        ViewerRow {
            case: "a viewer that states no country, under a blocklist naming none of its own",
            stated_country: None,
            refused: false,
        },
    ];
    each_repeated_viewer_of(
        "a blocklisted function URL origin asked again",
        "cf-geo-repeat-blocklist",
        &restrictions("blacklist", &["RU", "CN", "KP"]),
        rows,
    )
    .await;
}

/// RULE, over a `whitelist`: the locations it names are the countries CloudFront DOES distribute
/// the content in, so every request of a viewer anywhere else is refused at the edge with no
/// origin request made, while every request of a viewer in a named country is served the
/// origin's answer to that request.
#[tokio::test]
async fn an_allowlisted_viewer_is_served_on_every_request() {
    // The rows differ along whether the viewer's country is one the allowlist names, the case
    // it is stated in, and a viewer that states none at all.
    let rows: &[ViewerRow] = &[
        ViewerRow {
            case: "a country the allowlist names",
            stated_country: Some("DE"),
            refused: false,
        },
        ViewerRow {
            case: "another country it names, stated in lower case",
            stated_country: Some("fr"),
            refused: false,
        },
        ViewerRow {
            case: "a country the allowlist leaves out",
            stated_country: Some("RU"),
            refused: true,
        },
    ];
    each_repeated_viewer_of(
        "an allowlisted function URL origin asked again",
        "cf-geo-repeat-allowlist",
        &restrictions("whitelist", &["DE", "FR"]),
        rows,
    )
    .await;
}
