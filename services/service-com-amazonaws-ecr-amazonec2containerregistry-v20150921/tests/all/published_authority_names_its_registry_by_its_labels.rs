// SPDX-License-Identifier: CC0-1.0

//! Whether a published repository address names its registry BY ITS LABELS: it does not, and
//! this suite is what holds that line.
//!
//! The rule under test: **the authority of `Repository$repositoryUri` carries no registry name
//! of AWS's own layout — it is an ADDRESS this emulator answers that registry at, and nothing in
//! it is a name a client of this emulator cannot resolve.** `AuthorizationData$proxyEndpoint`
//! writes down the layout AWS publishes a registry under — "The Amazon ECR registry URL format
//! is `https://aws_account_id.dkr.ecr.region.amazonaws.com`" — and that name is AWS's to serve:
//! it resolves at genuine Amazon ECR, so announcing it, or announcing those labels over a zone
//! a stock resolver answers for `localhost` alone, hands a container client a value it either
//! cannot resolve or resolves outside the emulated environment — with the credential its `docker
//! login` was issued with. So the value this registry publishes is the address of the socket
//! serving that registry, and WHICH registry holds the repository is reported beside it
//! (`crate::published_authority_resolves_to_the_registry_serving_it`, which resolves the address
//! and reaches the registry at it).
//!
//! What this suite therefore checks is the NEGATIVE half, over every operation that reports a
//! repository: no published value carries the labels of a registry host, none carries a name
//! under a zone AWS publishes its own endpoints in, and the one value a `docker login` is
//! pointed at is an address too.
//!
//! The rows differ along what the rule generalises over: the Region — and so the partition —
//! whose registry holds the repository, and the form of the repository's own name.

use serde_json::{json, Value};

use crate::wire::{at, emulator, ok_in_region};

/// The two fixed labels every Amazon ECR registry host carries between the owning account's id
/// and the Region, as the registry URL format `AuthorizationData$proxyEndpoint` documents it
/// (`https://aws_account_id.dkr.ecr.region.amazonaws.com`). Spelled out here rather than
/// imported, so a published value that slips into that layout fails these rows.
const REGISTRY_LABEL_RUN: &str = ".dkr.ecr.";

/// The DNS suffixes AWS publishes its OWN endpoints under: a name in one of them resolves at
/// genuine AWS infrastructure or nowhere near this process. Spelled out here rather than
/// imported, so a published value slipping into one of them fails these rows.
const AWS_ENDPOINT_DNS_SUFFIXES: [&str; 4] =
    [".amazonaws.com", ".amazonaws.com.cn", ".api.aws", ".on.aws"];

/// One repository: the Region whose registry holds it and the repository's own name.
struct Row {
    case: &'static str,
    region: &'static str,
    repository: &'static str,
}

/// The rows the test drives.
const ROWS: &[Row] = &[
    Row {
        case: "the shortest name the pattern admits, in a commercial Region",
        region: "us-west-2",
        repository: "ab",
    },
    Row {
        case: "a namespaced name, in a partition with a DNS suffix of its own",
        region: "cn-north-1",
        repository: "team/app",
    },
    Row {
        case: "a name carrying the punctuation the pattern allows, in a GovCloud Region",
        region: "us-gov-east-1",
        repository: "a.b_c--d",
    },
];

/// The string at `pointer`, or a panic naming the case and the body that carried none.
fn text(case: &str, body: &Value, pointer: &str) -> String {
    at(body, pointer)
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a string at {pointer}, got {body}"))
        .to_string()
}

/// Assert that `published` is a value a client of this emulator can use: no registry name of
/// AWS's own layout, and no name under a zone AWS publishes its own endpoints in.
fn assert_names_no_aws_registry(case: &str, member: &str, published: &str) {
    let lowered = published.to_ascii_lowercase();
    assert!(
        !lowered.contains(REGISTRY_LABEL_RUN),
        "case {case:?}: expected {member} to carry no registry name of AWS's own layout \
         ({REGISTRY_LABEL_RUN:?}), got {published:?}"
    );
    for suffix in AWS_ENDPOINT_DNS_SUFFIXES {
        assert!(
            !lowered.contains(suffix),
            "case {case:?}: expected {member} to carry no name under {suffix:?}, a zone AWS \
             publishes its own endpoints in, got {published:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// RULE: nothing this registry publishes for a repository names a registry the way AWS names
// one — the value is an address of this emulator, so a client that resolves it reaches this
// process and nothing else.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn no_published_value_names_a_registry_the_way_aws_names_one() {
    for row in ROWS {
        let case = format!("{} ({}, {})", row.case, row.region, row.repository);
        let router = emulator();

        let created = ok_in_region(
            &router,
            &case,
            row.region,
            "CreateRepository",
            &json!({"repositoryName": row.repository}),
        )
        .await;
        assert_names_no_aws_registry(
            &case,
            "the URI the create published",
            &text(&case, &created, "/repository/repositoryUri"),
        );

        // Every other operation that reports the repository, and the delete that echoes the
        // record it removed.
        for (operation, body, pointer) in [
            (
                "DescribeRepositories",
                json!({"repositoryNames": [row.repository]}),
                "/repositories/0/repositoryUri",
            ),
            (
                "DeleteRepository",
                json!({"repositoryName": row.repository}),
                "/repository/repositoryUri",
            ),
        ] {
            let answered = ok_in_region(&router, &case, row.region, operation, &body).await;
            assert_names_no_aws_registry(
                &case,
                &format!("the URI {operation} published"),
                &text(&case, &answered, pointer),
            );
        }

        // And the one value a `docker login` is pointed at, which is dialled as it was handed
        // over.
        let issued = ok_in_region(
            &router,
            &case,
            row.region,
            "GetAuthorizationToken",
            &json!({}),
        )
        .await;
        assert_names_no_aws_registry(
            &case,
            "the registry URL a docker login is pointed at",
            &text(&case, &issued, "/authorizationData/0/proxyEndpoint"),
        );
    }
}
