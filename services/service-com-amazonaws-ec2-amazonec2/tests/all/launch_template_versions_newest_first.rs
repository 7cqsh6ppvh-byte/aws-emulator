// SPDX-License-Identifier: CC0-1.0

//! The ORDER a template's versions come back in, generalised over HOW MANY it holds and how
//! the request asks for them — driven end to end over the wire the service speaks
//! (`ec2Query`) through the crate's shared [`super::ec2_query`] harness.
//!
//! RULE under test: `DescribeLaunchTemplateVersions` reports the selected versions of one
//! template NEWEST FIRST — descending `versionNumber` — whatever order the request named them
//! in and however many the template holds, and a page's token resumes that same order, so a
//! client reading `launchTemplateVersionSet` positionally reads the newest version at the
//! front. SOURCE: the recorded answers of this operation, which report a two-version template
//! as `versionNumber` 2 and then 1.
//!
//! [`super::launch_template_version_set_order`] is the suite that owns the rule over the
//! SELECTION a request makes (numbers, aliases, bounds) and the `defaultVersion` flag; this
//! one generalises it along the two axes that suite holds fixed: the COUNT of versions held,
//! walked up one at a time, and the page size the walk is cut at for each of those counts.
//!
//! Nothing here waits on the wall clock, and nothing reaches into the state struct: a
//! response that is not computed from persisted state cannot pass.

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, indexed};
use super::wire::{child, child_text, document};

/// The Region every call here is signed for. A launch template carries no Region member, so
/// the Region only selects the ec2Query envelope.
const REGION: &str = "us-east-1";

/// An AMI id of the right FORM for the launch parameters every version carries: a launch
/// template stores its parameters without resolving them, so which image it names is not the
/// subject.
const SOME_AMI: &str = "ami-0123456789abcdef0";

/// The most versions one row of this suite builds. Eight is past every count the neighbouring
/// suite covers (one, two, three and five), so the order is asserted on counts it did not
/// exercise as well as on the ones it did.
const MOST_VERSIONS: i64 = 8;

/// A `(key, value)` request parameter.
fn p(key: &str, value: &str) -> (String, String) {
    (key.to_string(), value.to_string())
}

/// One `LaunchTemplateData.<member>` parameter.
fn data(member: &str, value: &str) -> (String, String) {
    p(&format!("LaunchTemplateData.{member}"), value)
}

/// One call that has to succeed, as the body it answered.
async fn ok(
    case: &str,
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
) -> String {
    let (status, body) = call(router, REGION, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// Every version number a `DescribeLaunchTemplateVersions` body carries, in the order the body
/// carries them. A reported version is the element with a `versionNumber` child of its own, so
/// nothing is read out of a shape that merely shares a member name.
fn reported_numbers(case: &str, body: &str) -> Vec<i64> {
    let parsed = document(case, body);
    parsed
        .descendants()
        .filter(|node| node.is_element() && child(*node, "versionNumber").is_some())
        .map(|node| {
            child_text(node, "versionNumber")
                .and_then(|number| number.parse::<i64>().ok())
                .unwrap_or_default()
        })
        .collect()
}

/// One template named `name` holding `held` versions, each version carrying a description of
/// its own so the ITEM at a position can be told apart from its number. Answers its id.
async fn template_with_versions(
    case: &str,
    router: &MultiServiceRouter,
    name: &str,
    held: i64,
) -> String {
    let body = ok(
        case,
        router,
        "CreateLaunchTemplate",
        &[
            p("LaunchTemplateName", name),
            data("ImageId", SOME_AMI),
            p("VersionDescription", "version 1"),
        ],
    )
    .await;
    let launch_template_id = element(&body, "launchTemplateId")
        .unwrap_or_else(|| panic!("case {case:?}: the create must report the id it minted: {body}"));
    for number in 2..=held {
        ok(
            case,
            router,
            "CreateLaunchTemplateVersion",
            &[
                p("LaunchTemplateId", &launch_template_id),
                data("ImageId", SOME_AMI),
                p("VersionDescription", &format!("version {number}")),
            ],
        )
        .await;
    }
    launch_template_id
}

/// The version numbers of a template holding `held` versions, newest first — what every read
/// below must report.
fn newest_first(held: i64) -> Vec<i64> {
    (1..=held).rev().collect()
}

/// RULE: however many versions a template holds, one read reports them newest first — and the
/// same holds when the request NAMES them, in the order a client would most plausibly mistake
/// for the reported one (oldest first).
#[tokio::test]
async fn a_template_of_any_size_reports_its_versions_newest_first() {
    let (router, _engine) = super::ec2_query::emulator();

    for held in 1..=MOST_VERSIONS {
        let case = format!("{held} version(s) held");
        let launch_template_id =
            template_with_versions(&case, &router, &format!("newest.first-{held}"), held).await;
        let expected = newest_first(held);

        // Naming no version: every version the template holds.
        let body = ok(
            &case,
            &router,
            "DescribeLaunchTemplateVersions",
            &[p("LaunchTemplateId", &launch_template_id)],
        )
        .await;
        let reported = reported_numbers(&case, &body);
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the versions {expected:?} newest first, got {reported:?}"
        );
        // The item moved with its number: the description of each reported version is its own.
        let parsed = document(&case, &body);
        let described: Vec<Option<String>> = parsed
            .descendants()
            .filter(|node| node.is_element() && child(*node, "versionNumber").is_some())
            .map(|node| child_text(node, "versionDescription"))
            .collect();
        let expected_descriptions: Vec<Option<String>> = expected
            .iter()
            .map(|number| Some(format!("version {number}")))
            .collect();
        assert_eq!(
            described, expected_descriptions,
            "case {case:?}: expected the descriptions {expected_descriptions:?} in that order, \
             got {described:?}"
        );

        // Naming every version OLDEST first: the request's order is not the reported one.
        let named: Vec<String> = (1..=held).map(|number| number.to_string()).collect();
        let mut params = vec![p("LaunchTemplateId", &launch_template_id)];
        params.extend(indexed(
            "LaunchTemplateVersion",
            &named.iter().map(String::as_str).collect::<Vec<&str>>(),
        ));
        let body = ok(&case, &router, "DescribeLaunchTemplateVersions", &params).await;
        let reported = reported_numbers(&case, &body);
        assert_eq!(
            reported, expected,
            "case {case:?}: naming the versions oldest first must still answer them newest \
             first, got {reported:?}"
        );
    }
}

/// RULE across a PAGE BOUNDARY, for every count: a walk of the pages reports every version
/// exactly once in that same order, whatever page size cuts it.
#[tokio::test]
async fn every_page_size_walks_the_versions_newest_first() {
    let (router, _engine) = super::ec2_query::emulator();

    for held in 1..=MOST_VERSIONS {
        let launch_template_id = template_with_versions(
            &format!("{held} version(s) held"),
            &router,
            &format!("newest.paged-{held}"),
            held,
        )
        .await;
        let expected = newest_first(held);

        // Every page size that cuts the set at some position, and one past the versions held.
        for page_size in 1..=held + 1 {
            let case = format!("{held} version(s) held, MaxResults={page_size}");
            let mut walked: Vec<i64> = Vec::new();
            let mut token: Option<String> = None;
            let mut pages = 0;
            loop {
                let mut params = vec![
                    p("LaunchTemplateId", &launch_template_id),
                    p("MaxResults", &page_size.to_string()),
                ];
                if let Some(cursor) = &token {
                    params.push(p("NextToken", cursor));
                }
                let body = ok(&case, &router, "DescribeLaunchTemplateVersions", &params).await;
                let reported = reported_numbers(&case, &body);
                assert!(
                    i64::try_from(reported.len()).unwrap_or(i64::MAX) <= page_size,
                    "case {case:?}: a page carries at most {page_size} versions, got \
                     {reported:?}"
                );
                walked.extend(reported);
                token = element(&body, "nextToken");
                pages += 1;
                assert!(
                    pages <= held + 1,
                    "case {case:?}: the walk must terminate, got {walked:?} so far"
                );
                if token.is_none() {
                    break;
                }
            }
            assert_eq!(
                walked, expected,
                "case {case:?}: walking the pages must report every version once, newest \
                 first, got {walked:?}"
            );
        }
    }
}
