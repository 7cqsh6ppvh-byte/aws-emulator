// SPDX-License-Identifier: CC0-1.0

//! The published text of the action-catalog rows whose fault is an API ERROR, and of the one
//! action whose whole effect is elapsed time, end to end over HTTP.
//!
//! Every assertion here goes through the router, so each case exercises routing,
//! deserialization, the handler and serialization — the same path a client takes.
//!
//! The rule under test: an action's `description` is published, service-owned text keyed by
//! the action id, so both readers of the one catalog (`ListActions` and `GetAction`) report
//! the string the service publishes for THAT id — character for character, wording, sentence
//! count and closing punctuation included — and never a summary of what the action does in
//! this emulator's own words. The consequences are assertable over the whole catalog without
//! knowing one string: a row's text is the same from either reader, on any page, under any
//! signing Region and however often it is read, and it is the row's own rather than a
//! sibling's.
//!
//! SOURCE for the expected strings in [`PUBLISHED_TEXT`]: the published catalog itself, as
//! the recorded `ListActions` page establishes it for these ids — the Smithy model carries
//! neither the catalog's text nor its membership (`ActionSummary$description` targets
//! `ActionDescription`, `@length(min: 0, max: 512)`, `pattern ^[\s\S]+$`, documented only as
//! "The description for the action."), so the served response is the authority. The strings
//! are written out here rather than imported from `src/state/catalog.rs`, so a row restated
//! in that table fails this suite instead of agreeing with it; a row whose published string
//! is not established carries no row here, because an expectation copied from this emulator's
//! own table would assert nothing.
//!
//! The HTTP harness is the shared one in `experiment_lifecycle.rs`.

use std::collections::BTreeMap;

use serde_json::Value;
use smithy_server_runtime::MultiServiceRouter;

use crate::experiment_lifecycle::{emulator, send, FALLBACK_REGION};

/// `ActionDescription`'s modelled ceiling (`@length(min: 0, max: 512)`).
const DESCRIPTION_CEILING: usize = 512;

/// `ListActionsMaxResults`' modelled bounds (`@range(min: 1, max: 100)`).
const MAX_RESULTS_FLOOR: i32 = 1;
/// See [`MAX_RESULTS_FLOOR`].
const MAX_RESULTS_CEILING: i32 = 100;

/// Regions to sign with: the Region decides the ARN a reader reports and nothing about the
/// published text. The last one is not a Region at all, which the harness answers from the
/// fallback.
const SIGNING_REGIONS: &[&str] = &[FALLBACK_REGION, "eu-west-1", "ap-southeast-4", "not a region"];

/// The published description of each action id whose string the recorded catalog page
/// establishes and this fix transcribed, plus two rows established earlier that no cause of
/// this fix cited (`aws:ebs:pause-volume-io`, `aws:ec2:stop-instances`).
///
/// The rows differ along what the rule generalises over, because the published strings follow
/// no one pattern and a row's text cannot be derived from a sibling's:
///
/// * the number of sentences — one for every row but `aws:fis:wait`, which publishes two, the
///   second naming what keeps running while the action does;
/// * the opening and mood — the imperative (`aws:fis:inject-api-*`, `aws:fis:wait`,
///   `aws:ec2:stop-instances`) and the verb in the third person (`aws:kinesis:stream-*`,
///   `aws:ebs:pause-volume-io`);
/// * the subject the text names — an AWS service whose callers and operations are picked out,
///   the requests made to a targeted resource, the resource itself, or nothing but a duration;
/// * the closing punctuation — a period on every row but `aws:ebs:pause-volume-io`, which
///   publishes none;
/// * how the fault is named — `internal error`, `throttled`, `unavailable error`,
///   `expired iterator exception` and `provisioned throughput exception` are the per-id
///   difference between otherwise parallel rows, so a row shaped after its sibling's is wrong
///   on exactly that word;
/// * the number of targets the action publishes — none for `aws:fis:wait`, one for the rest;
/// * the service the id belongs to: five of them.
const PUBLISHED_TEXT: &[(&str, &str)] = &[
    (
        "aws:ebs:pause-volume-io",
        "Pauses IO for a set of EBS volumes",
    ),
    ("aws:ec2:stop-instances", "Stop the specified EC2 instances."),
    (
        "aws:fis:inject-api-internal-error",
        "Cause an AWS service to return internal error responses for specific callers and \
         operations.",
    ),
    (
        "aws:fis:inject-api-throttle-error",
        "Cause an AWS service to return throttled responses for specific callers and \
         operations.",
    ),
    (
        "aws:fis:inject-api-unavailable-error",
        "Cause an AWS service to return unavailable error responses for specific callers and \
         operations.",
    ),
    (
        "aws:fis:wait",
        "Wait for the specified duration. Stop condition monitoring will continue during this \
         time.",
    ),
    (
        "aws:kinesis:stream-expired-iterator-exception",
        "Returns expired iterator exception responses for requests for the targeted Kinesis \
         Data Streams.",
    ),
    (
        "aws:kinesis:stream-provisioned-throughput-exception",
        "Returns provisioned throughput exception responses for requests for the targeted \
         Kinesis Data Streams.",
    ),
];

/// Every action `ListActions` reports, walked at `page_size` and concatenated in the order the
/// pages reported them, signed for `region`.
async fn walk(router: &MultiServiceRouter, page_size: Option<i32>, region: &str) -> Vec<Value> {
    let case = format!("ListActions at maxResults={page_size:?} signed for {region}");
    let mut collected: Vec<Value> = Vec::new();
    let mut next: Option<String> = None;
    for page in 0..=256 {
        let mut query: Vec<String> = Vec::new();
        if let Some(size) = page_size {
            query.push(format!("maxResults={size}"));
        }
        if let Some(token) = &next {
            query.push(format!("nextToken={token}"));
        }
        let uri = if query.is_empty() {
            "/actions".to_string()
        } else {
            format!("/actions?{}", query.join("&"))
        };
        let answer = send(router, "GET", &uri, None, region).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?} page {page}: expected HTTP 200, got {} with {:?}",
            answer.status, answer.body
        );
        let actions = answer
            .member("actions")
            .as_array()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?} page {page}: expected an actions list, got {:?}",
                    answer.body
                )
            })
            .clone();
        collected.extend(actions);
        match answer.body["nextToken"].as_str() {
            None => {
                assert!(
                    !collected.is_empty(),
                    "case {case:?}: expected the published catalog to report some action"
                );
                return collected;
            }
            Some(token) => next = Some(token.to_string()),
        }
    }
    panic!("case {case:?}: pagination did not terminate");
}

/// The id -> description map a page walk reported.
fn text_by_id(case: &str, listed: &[Value]) -> BTreeMap<String, String> {
    listed
        .iter()
        .map(|action| {
            let id = action["id"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: no id on a listed action: {action:?}"))
                .to_string();
            let description = action["description"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("case {case:?}: no description on the action {id:?}: {action:?}")
                })
                .to_string();
            (id, description)
        })
        .collect()
}

/// The `description` `GetAction` reports for `id`, signed for `region`.
async fn point_read(router: &MultiServiceRouter, id: &str, region: &str) -> String {
    let answer = send(router, "GET", &format!("/actions/{id}"), None, region).await;
    assert_eq!(
        answer.status, 200,
        "case {id:?}: expected HTTP 200 reading a published action, got {} with {:?}",
        answer.status, answer.body
    );
    answer.member("action")["description"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case {id:?}: expected GetAction to report a description, got {:?}",
                answer.body
            )
        })
        .to_string()
}

#[tokio::test]
async fn each_row_reports_its_published_text_from_both_readers() {
    let router = emulator();
    // A page size that cuts the catalog into several pages, so a row's text is asserted
    // wherever in the listing it falls.
    let listed = text_by_id("published rows", &walk(&router, Some(5), FALLBACK_REGION).await);

    for (id, published) in PUBLISHED_TEXT {
        let case = *id;
        let reported = listed.get(*id).map(String::as_str);
        assert_eq!(
            reported,
            Some(*published),
            "case {case:?}: expected the listing to publish {published:?}, got {reported:?}"
        );

        let read = point_read(&router, id, FALLBACK_REGION).await;
        assert_eq!(
            read, *published,
            "case {case:?}: expected the point read to report {published:?}, got {read:?}"
        );
    }
}

#[tokio::test]
async fn a_published_row_is_not_shaped_after_its_sibling() {
    // The three API-error rows and the two stream-exception rows are otherwise parallel: what
    // distinguishes them is the fault each one names, so a row restated after its sibling's
    // text — the defect this fix is about — collapses that difference. Driven from the served
    // listing, not from the table.
    let router = emulator();
    let listed = text_by_id("siblings", &walk(&router, None, FALLBACK_REGION).await);

    for (family, fault_words) in [
        (
            [
                "aws:fis:inject-api-internal-error",
                "aws:fis:inject-api-throttle-error",
                "aws:fis:inject-api-unavailable-error",
            ]
            .as_slice(),
            ["internal error", "throttled", "unavailable error"].as_slice(),
        ),
        (
            [
                "aws:kinesis:stream-expired-iterator-exception",
                "aws:kinesis:stream-provisioned-throughput-exception",
            ]
            .as_slice(),
            ["expired iterator exception", "provisioned throughput exception"].as_slice(),
        ),
    ] {
        for (id, fault) in family.iter().zip(fault_words) {
            let case = *id;
            let text = listed
                .get(*id)
                .unwrap_or_else(|| panic!("case {case:?}: the catalog publishes this action"));
            assert!(
                text.contains(fault),
                "case {case:?}: expected the published text to name the fault {fault:?}, got \
                 {text:?}"
            );
            for other in fault_words.iter().filter(|other| *other != fault) {
                assert!(
                    !text.contains(other),
                    "case {case:?}: expected the published text not to name a sibling's fault \
                     ({other:?}), got {text:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn the_published_text_does_not_depend_on_the_page_size_the_region_or_the_reader() {
    let router = emulator();
    let catalog_size = i32::try_from(
        walk(&router, Some(MAX_RESULTS_CEILING), FALLBACK_REGION)
            .await
            .len(),
    )
    .expect("the catalog size fits an i32");
    let expected = text_by_id("baseline", &walk(&router, None, FALLBACK_REGION).await);

    // Each case is a page size: the modelled floor (one action per page), one that cuts the
    // catalog into several pages, exactly the catalog, one past it, and the modelled ceiling.
    for page_size in [
        Some(MAX_RESULTS_FLOOR),
        Some(6),
        Some(catalog_size),
        Some(catalog_size + 1),
        Some(MAX_RESULTS_CEILING),
    ] {
        let case = format!("maxResults={page_size:?}");
        let served = text_by_id(&case, &walk(&router, page_size, FALLBACK_REGION).await);
        assert_eq!(
            served, expected,
            "case {case:?}: expected every action's published text to be the text the unpaged \
             listing published, got {served:?}"
        );
    }

    for region in SIGNING_REGIONS {
        let case = format!("signed for {region}");
        let served = text_by_id(&case, &walk(&router, Some(8), region).await);
        assert_eq!(
            served, expected,
            "case {case:?}: expected every action's published text to be Region-independent, \
             got {served:?}"
        );
        for (id, published) in &PUBLISHED_TEXT.iter().copied().collect::<BTreeMap<_, _>>() {
            let read = point_read(&router, id, region).await;
            assert_eq!(
                read, *published,
                "case {case:?} ({id:?}): expected the point read to report {published:?}, got \
                 {read:?}"
            );
        }
    }

    // Reading published data changes nothing a later caller sees, in either reader.
    for (id, published) in PUBLISHED_TEXT {
        let again = point_read(&router, id, FALLBACK_REGION).await;
        assert_eq!(
            again, *published,
            "case {id:?}: expected a repeated point read to report {published:?}, got {again:?}"
        );
    }
    let relisted = text_by_id("re-listed", &walk(&router, None, FALLBACK_REGION).await);
    assert_eq!(
        relisted, expected,
        "case re-list: expected the listing to publish the text it did before, got {relisted:?}"
    );

    // Every row of the catalog, cited by this fix or not, stays inside the modelled bounds and
    // carries text of its own.
    let mut seen: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (id, text) in &expected {
        assert!(
            !text.is_empty() && text.chars().count() <= DESCRIPTION_CEILING,
            "case {id:?}: expected a description matching ^[\\s\\S]+$ of at most \
             {DESCRIPTION_CEILING} characters, got {text:?}"
        );
        assert!(
            text.trim() == text,
            "case {id:?}: expected published text with no padding, got {text:?}"
        );
        seen.entry(text.as_str()).or_default().push(id.as_str());
    }
    let shared: Vec<(&&str, &Vec<&str>)> =
        seen.iter().filter(|(_, ids)| ids.len() > 1).collect();
    assert!(
        shared.is_empty(),
        "case distinct-text: expected each published action to carry its own description, got \
         {shared:?}"
    );
}
