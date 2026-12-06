// SPDX-License-Identifier: CC0-1.0

//! WHICH BUILD OF A PUBLISHED FAMILY IS THE CURRENT ONE — end to end over the ec2Query wire
//! through the crate's shared [`super::ec2_query`] harness.
//!
//! The rule under test: a published AMI family is republished on a schedule, so the build its
//! public Systems Manager parameter resolves to ("the name of the public Systems Manager
//! parameter that resolves to this AMI", `Image$PublicSsmParameterName`) is the family's
//! NEWEST build: its `CreationDate` post-dates every build of the same family the catalog
//! publishes as superseded, and a superseded build is one whose `DeprecationTime` ("the date
//! and time to deprecate the AMI") has already passed — which is what makes a freshness
//! derivation ("is this instance running an outdated image?") answer the way it does on AWS,
//! and what makes the deprecated/current contrast a `DescribeImages` reads available however
//! long this emulator has been running.
//!
//! The rows span what the rule generalises over: the families whose standard support has
//! ended and so publish superseded builds beside their current one, and a family still in
//! support, whose builds all report a deprecation time that is still AHEAD — the contrast
//! that the rule is about supersession rather than about one family. Each family is read by
//! the name pattern a client writes and by its own parameter name, never by an id or a date
//! written here.

use std::time::{SystemTime, UNIX_EPOCH};

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{as_timestamp, call, filters, indexed};
use super::wire::{child, child_text, document, param, Param};

/// The Region every call of this suite is signed for.
const REGION: &str = "us-east-1";

/// One published family to read: the name pattern a client resolving it writes, and the
/// public parameter the family's current build is published under.
struct Family {
    case: &'static str,
    pattern: &'static str,
    parameter: &'static str,
    /// Whether the catalog publishes superseded (deprecated) builds of this family.
    supersedes: bool,
}

/// The families: the one whose standard support has ended, which therefore publishes
/// superseded builds, and a family still in support, which publishes none.
const FAMILIES: &[Family] = &[
    Family {
        case: "Amazon Linux 2 x86_64 gp2, a family whose support has ended",
        pattern: "amzn2-ami-hvm-2.0.*-x86_64-gp2",
        parameter: "/aws/service/ami-amazon-linux-latest/amzn2-ami-hvm-x86_64-gp2",
        supersedes: true,
    },
    Family {
        case: "Amazon Linux 2023 arm64, a family still in support",
        pattern: "al2023-ami-2023.*-kernel-6.18-arm64",
        parameter: "/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-6.18-arm64",
        supersedes: false,
    },
];

/// One image row of a response: the members this suite reads.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Image {
    name: String,
    creation_date: String,
    deprecation_time: Option<String>,
    parameter: Option<String>,
}

/// Every image a `DescribeImages` body reports.
fn images(case: &str, body: &str) -> Vec<Image> {
    let parsed = document(case, body);
    parsed
        .descendants()
        .filter(|node| node.is_element() && child(*node, "imageId").is_some())
        .map(|node| Image {
            name: child_text(node, "name").unwrap_or_default(),
            creation_date: child_text(node, "creationDate").unwrap_or_default(),
            deprecation_time: child_text(node, "deprecationTime"),
            parameter: child_text(node, "publicSsmParameterName"),
        })
        .collect()
}

/// The images the family `pattern` matches, with the deprecated ones included when `include`.
async fn builds(
    router: &MultiServiceRouter,
    case: &str,
    pattern: &str,
    include: bool,
) -> Vec<Image> {
    let mut params: Vec<Param> = indexed("Owner", &["amazon"]);
    params.extend(filters(&[("name", &[pattern])]));
    if include {
        params.push(param("IncludeDeprecated", "true"));
    }
    let (status, body) = call(router, REGION, "DescribeImages", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeImages, got {status} with body {body}"
    );
    images(case, &body)
}

/// `timestamp` as seconds since the epoch, which is what the order of two instants is read
/// through.
fn instant(case: &str, timestamp: &str) -> f64 {
    as_timestamp(timestamp)
        .unwrap_or_else(|| panic!("case {case:?}: {timestamp:?} must be an ISO 8601 instant"))
}

/// Now, as the same seconds, for reading whether a deprecation time has passed.
fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

/// The build a family's parameter resolves to post-dates every superseded build of that
/// family, and each superseded build was deprecated before now and published before that.
#[tokio::test]
async fn the_build_a_family_publishes_post_dates_every_superseded_build_of_it() {
    let (router, _engine) = super::ec2_query::emulator();

    for family in FAMILIES {
        let case = family.case;
        let all = builds(&router, case, family.pattern, true).await;
        assert!(
            !all.is_empty(),
            "case {case:?}: the catalog must publish that family, got an empty set"
        );
        // The CURRENT build is the one the family's own parameter resolves to, read off the
        // image rather than picked by date, so the assertion below is about the order rather
        // than about how the current build was chosen.
        let current = all
            .iter()
            .find(|image| image.parameter.as_deref() == Some(family.parameter))
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: one build must carry the family's parameter {:?}, got {all:?}",
                    family.parameter
                )
            });
        let superseded: Vec<&Image> = all
            .iter()
            .filter(|image| {
                image
                    .deprecation_time
                    .as_deref()
                    .is_some_and(|at| instant(case, at) < now())
            })
            .collect();
        assert_eq!(
            !superseded.is_empty(),
            family.supersedes,
            "case {case:?}: expected superseded builds: {}, got {superseded:?}",
            family.supersedes
        );

        let current_at = instant(case, &current.creation_date);
        for build in &superseded {
            let row = format!("{case}: the superseded build {:?}", build.name);
            let built_at = instant(&row, &build.creation_date);
            assert!(
                current_at > built_at,
                "case {row:?}: the build the parameter resolves to ({:?}) must post-date it \
                 ({:?})",
                current.creation_date,
                build.creation_date
            );
            let deprecated_at = build
                .deprecation_time
                .as_deref()
                .map(|at| instant(&row, at))
                .unwrap_or_default();
            assert!(
                deprecated_at > built_at,
                "case {row:?}: a build cannot be deprecated before it was published, got \
                 created {:?} and deprecated {:?}",
                build.creation_date,
                build.deprecation_time
            );
        }

        // The current build is not deprecated: it carries no deprecation time at all, or one
        // that is still ahead — which is why a plain describe reports it.
        if let Some(at) = current.deprecation_time.as_deref() {
            assert!(
                instant(case, at) > now(),
                "case {case:?}: the build a parameter resolves to is not a deprecated one, got \
                 {at:?}"
            );
        }
    }
}

/// A plain read of a family reports its current build and leaves every superseded build out;
/// `IncludeDeprecated` brings exactly those back.
#[tokio::test]
async fn a_plain_read_of_a_family_reports_the_current_build_and_not_the_superseded_ones() {
    let (router, _engine) = super::ec2_query::emulator();

    for family in FAMILIES {
        let case = family.case;
        let all = builds(&router, case, family.pattern, true).await;
        let plain = builds(&router, case, family.pattern, false).await;
        let current: Vec<&Image> = all
            .iter()
            .filter(|image| image.parameter.as_deref() == Some(family.parameter))
            .collect();
        for build in &current {
            assert!(
                plain.iter().any(|reported| reported.name == build.name),
                "case {case:?}: a plain read must report the current build {:?}, got {plain:?}",
                build.name
            );
        }
        for build in all.iter().filter(|image| {
            image
                .deprecation_time
                .as_deref()
                .is_some_and(|at| instant(case, at) < now())
        }) {
            assert!(
                !plain.iter().any(|reported| reported.name == build.name),
                "case {case:?}: a plain read must leave the superseded build {:?} out, got \
                 {plain:?}",
                build.name
            );
        }
        assert_eq!(
            plain.len() < all.len(),
            family.supersedes,
            "case {case:?}: IncludeDeprecated adds exactly the superseded builds, got {} of {}",
            plain.len(),
            all.len()
        );
    }
}
