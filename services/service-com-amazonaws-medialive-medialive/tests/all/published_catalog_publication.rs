// SPDX-License-Identifier: CC0-1.0

//! The PUBLICATION data of the AWS-provided cloudwatch alarm template catalog,
//! end to end over the restJson1 wire: the instant each published group reports
//! as its `CreatedAt`, and the number of templates each published group holds.
//!
//! Two rules, each asserted over a table that spans the whole published catalog
//! rather than one recorded group:
//!
//! 1. A published group's `CreatedAt` (`__timestampIso8601`,
//!    `@timestampFormat("date-time")`, `@required` on
//!    `CloudWatchAlarmTemplateGroupSummary`) is the instant the catalog publishes
//!    THAT group at — a property of that entry, so it is carried per group
//!    rather than shared by the catalog, it is reported to the precision the
//!    catalog holds it at, and it is the same on every call and in every process
//!    because nothing about a published entry comes from the local clock. A
//!    client can therefore order or filter the catalog by it and tell the groups
//!    apart.
//! 2. A published group's `TemplateCount` ("The number of templates in a group")
//!    is the number of templates the catalog publishes IN that group, so a
//!    client that sizes or pages `ListCloudWatchAlarmTemplates` by it reads every
//!    template of the group and skips none.
//!
//! The rows differ along what the rules generalise over: every published group
//! (ten of them, differing in the workflow family they cover, the target
//! resource types their templates watch and how many templates they hold), the
//! two identifier forms the template listing's `GroupIdentifier` admits, and the
//! region and process the catalog is read through.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use smithy_server_runtime::MultiServiceRouter;

use crate::support::{is_aws_provided, list_entries, percent_encoded, reported, timestamp, GROUPS, TEMPLATES};
use crate::wire::{call_in_region, medialive, DEFAULT_REGION};

/// The instant the catalog publishes `AWS-CloudFrontGeneralWorkflows` at, as the
/// recordings of this catalog report that group's `createdAt`. Published data,
/// not a per-run value: it is the same on every call, so it is spelled here to
/// pin both the instant and the sub-second precision it travels at.
const PUBLISHED_INSTANT_OF_THE_CLOUDFRONT_GROUP: &str = "2024-04-09T16:15:25.342Z";

/// How many templates the catalog publishes in each published group, as that
/// group's `templateCount` reports it in the recordings of this catalog. The
/// catalog's own data — a client sizes a follow-up listing by it — spelled here
/// so the suite pins the published counts rather than echoing the table the
/// service builds them from.
const PUBLISHED_TEMPLATE_COUNTS: [(&str, usize); 10] = [
    ("AWS-CloudFrontGeneralWorkflows", 2),
    ("AWS-MediaConnectArqProtocolWorkflows", 5),
    ("AWS-MediaConnectCdiJpegxsWorkflows", 3),
    ("AWS-MediaConnectInputFailoverWorkflows", 6),
    ("AWS-MediaConnectRtpWorkflows", 4),
    ("AWS-MediaLiveMultiplexWorkflows", 8),
    ("AWS-MediaLiveToMediaPackageWorkflows", 11),
    ("AWS-MediaLiveUdpAndRtmpWorkflows", 9),
    ("AWS-MediaPackageGeneralWorkflows", 3),
    ("AWS-MediaTailorAdInsertionWorkflows", 5),
];

/// The groups the SERVICE publishes, keyed by the name it publishes them under.
async fn published_groups(router: &MultiServiceRouter, region: &str) -> BTreeMap<String, Value> {
    list_entries(router, region, GROUPS, "cloudWatchAlarmTemplateGroups")
        .await
        .into_iter()
        .filter(is_aws_provided)
        .map(|group| {
            (
                group["name"].as_str().unwrap_or_default().to_string(),
                group,
            )
        })
        .collect()
}

/// Every template the SERVICE publishes in `region`.
async fn published_templates(router: &MultiServiceRouter, region: &str) -> Vec<Value> {
    list_entries(router, region, TEMPLATES, "cloudWatchAlarmTemplates")
        .await
        .into_iter()
        .filter(is_aws_provided)
        .collect()
}

/// Rule: each published group carries the instant the catalog publishes THAT
/// group at — its own `CreatedAt`, reported at the precision the catalog holds
/// it, equal to its `ModifiedAt` (nothing has modified a published group), the
/// same on every call and in every process, and not shared with the other
/// published groups, so a client that orders or filters the catalog by
/// `CreatedAt` tells the groups apart.
///
/// The rows are every published group, read through two emulators of their own.
#[tokio::test]
async fn each_published_group_reports_its_own_publication_instant() {
    let first = medialive();
    let second = medialive();
    let here = published_groups(&first, DEFAULT_REGION).await;
    let again = published_groups(&first, DEFAULT_REGION).await;
    let elsewhere = published_groups(&second, "eu-central-1").await;

    assert_eq!(
        here.len(),
        PUBLISHED_TEMPLATE_COUNTS.len(),
        "expected the published catalog's groups, got {:?}",
        here.keys().collect::<Vec<_>>()
    );

    let mut instants: BTreeSet<String> = BTreeSet::new();
    // One reading of the clock for every row: a published instant is in the past
    // of the call whichever row reports it.
    let now = crate::support::unix_seconds(std::time::SystemTime::now());
    for (name, _) in PUBLISHED_TEMPLATE_COUNTS {
        let case = name;
        let group = here
            .get(name)
            .unwrap_or_else(|| panic!("case {case:?}: expected the published group to be listed"));

        // A date-time string naming an instant, which is what the member's
        // target shape carries; read through the crate's one wire-timestamp
        // reader so the FORM is pinned as well as the value.
        let created = timestamp(case, "createdAt", group);
        let modified = timestamp(case, "modifiedAt", group);
        assert_eq!(
            created, modified,
            "case {case:?}: expected a published group's modifiedAt to be its publication \
             instant, got {modified:?}"
        );

        // Published before this run: a published entry exists in every account
        // without anybody creating it, so its instant is not one this process
        // took from its clock.
        assert!(
            crate::support::epoch_seconds(created) < now,
            "case {case:?}: expected the publication instant in the past of the call, got {:?}",
            reported(group, "createdAt")
        );

        // The same instant on a second call and in a second process: the value
        // is the catalog's, not the caller's or the clock's.
        for (other_case, other) in [("read again", &again), ("another emulator", &elsewhere)] {
            let other_group = other.get(name).unwrap_or_else(|| {
                panic!("case {case:?}/{other_case}: expected the published group to be listed")
            });
            assert_eq!(
                reported(other_group, "createdAt"),
                reported(group, "createdAt"),
                "case {case:?}/{other_case}: expected one published instant, got {:?} vs {:?}",
                reported(other_group, "createdAt"),
                reported(group, "createdAt")
            );
        }

        assert!(
            instants.insert(reported(group, "createdAt")),
            "case {case:?}: expected each published group to carry its own publication instant, \
             got {:?} twice",
            reported(group, "createdAt")
        );
    }

    // The group whose publication instant the catalog discloses reports it, to
    // the sub-second precision a `date-time` carries.
    let cloudfront = &here[PUBLISHED_TEMPLATE_COUNTS[0].0];
    assert_eq!(
        reported(cloudfront, "createdAt"),
        PUBLISHED_INSTANT_OF_THE_CLOUDFRONT_GROUP,
        "case {:?}: expected the published instant of the catalog's first group, got {:?}",
        PUBLISHED_TEMPLATE_COUNTS[0].0,
        reported(cloudfront, "createdAt")
    );
}

/// Rule: a published group's `TemplateCount` is the number of templates the
/// catalog publishes in it — "the number of templates in a group" — so it equals
/// the templates the listing reports for that group, and a client that pages
/// `ListCloudWatchAlarmTemplates` by that count reads every one of them and is
/// handed no continuation token.
///
/// The rows are every published group, each read by both identifier forms
/// `GroupIdentifier` admits (its id and its current name).
#[tokio::test]
async fn each_published_group_reports_the_templates_the_catalog_publishes_in_it() {
    let router = medialive();
    let groups = published_groups(&router, DEFAULT_REGION).await;
    let templates = published_templates(&router, DEFAULT_REGION).await;

    let mut published_in_total = 0;
    for (name, count) in PUBLISHED_TEMPLATE_COUNTS {
        let case = name;
        let group = groups
            .get(name)
            .unwrap_or_else(|| panic!("case {case:?}: expected the published group to be listed"));
        let id = reported(group, "id");
        published_in_total += count;

        assert_eq!(
            group["templateCount"].as_u64(),
            Some(count as u64),
            "case {case:?}: expected the count of the templates the catalog publishes in it, \
             got {:?}",
            group["templateCount"]
        );

        // The templates really are there: the listing reports that many for the
        // group, each one published (ids of AWS-provided resources start with
        // `aws-`) and named uniquely.
        let held: Vec<&Value> = templates
            .iter()
            .filter(|template| reported(template, "groupId") == id)
            .collect();
        assert_eq!(
            held.len(),
            count,
            "case {case:?}: expected the group to hold the templates it advertises, got {}",
            held.len()
        );

        // What a client does with the count: ask for exactly that page of the
        // group's templates, by each form the filter admits, and read them all
        // in one page.
        for identifier in [id.as_str(), name] {
            let uri = format!(
                "{TEMPLATES}?groupIdentifier={}&maxResults={count}",
                percent_encoded(identifier)
            );
            let (status, body) = call_in_region(&router, DEFAULT_REGION, "GET", &uri, None).await;
            assert_eq!(
                status, 200,
                "case {case:?}/{identifier}: expected the filtered listing to answer 200, \
                 got {status}: {body}"
            );
            let page = body["cloudWatchAlarmTemplates"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert_eq!(
                page.len(),
                count,
                "case {case:?}/{identifier}: expected the group's {count} templates in one page \
                 sized by templateCount, got {}",
                page.len()
            );
            assert_eq!(
                body.get("nextToken").cloned().unwrap_or(Value::Null),
                Value::Null,
                "case {case:?}/{identifier}: expected no continuation past the group's \
                 templateCount, got {:?}",
                body.get("nextToken")
            );
        }
    }

    // Every published template belongs to a published group, so the catalog's
    // size is the sum of the counts its groups advertise.
    assert_eq!(
        templates.len(),
        published_in_total,
        "expected the published templates to be exactly those the published groups advertise, \
         got {} against {published_in_total}",
        templates.len()
    );
}
