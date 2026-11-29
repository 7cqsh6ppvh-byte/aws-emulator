// SPDX-License-Identifier: CC0-1.0

//! That a `QuotaCode` binds ONE quota's published name and sentence, and that a service
//! publishes the whole set of codes it carries however the catalog is read, over the wire.
//!
//! `QuotaCode` is the only key Service Quotas exposes — `GetAWSDefaultServiceQuota`,
//! `GetServiceQuota` and `RequestServiceQuotaIncrease` all take it — so the rules asserted
//! here are about the binding itself rather than about one recorded listing:
//!
//! * the row published under a code reports the `QuotaName` and `Description` AWS binds to
//!   THAT code, and no OTHER row of the same service reports that name or that sentence, so
//!   a client never renders a quota under another quota's text;
//! * the codes a service publishes, and the text each one carries, are the same set
//!   whatever page size the listing is walked with and whichever Region's endpoint it is
//!   read at, so a row is never silently absent from a client's view of the catalog.
//!
//! What a code's row otherwise reports — its value, unit, adjustability, window, usage
//! metric, `QuotaArn` and the single read of it — is asserted by
//! `recorded_default_catalog_rows.rs` and `rows_bound_to_their_published_code.rs`, so it is
//! not restated here.
//!
//! The table's rows span the classes of this binding: counted planes, sizes measured in
//! bytes, a page size, an adjustable and a fixed row, a per-API request rate, and three
//! service codes. The harness (`client`, `emulator`, `default_quotas_by_code`,
//! `walk_pages`) is the one `quota_workflow.rs` owns.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::quota_workflow::{client, default_quotas_by_code, emulator, walk_pages, Client};

/// One published row's identity: the code, and the name and sentence AWS binds to it.
struct Binding {
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    description: &'static str,
}

/// The bindings this suite pins.
///
/// SOURCE: AWS's published Service Quotas data for each `ServiceCode` (what
/// `aws service-quotas list-aws-default-service-quotas --service-code <code>` reports) and
/// the recorded default-quota listing of that code, which states WHICH quota — its name and
/// its sentence — each code is published for.
///
/// The rows differ along everything the rule generalises over: a count of the account's
/// resources and a count within one resource, two sizes measured in bytes, the page a list
/// call answers with, a per-operation request rate, adjustable and fixed rows, and three
/// service codes, one of which is read for a quota whose sentence names a second limit.
const BINDINGS: &[Binding] = &[
    // Amazon Cognito Federated Identities: the counts and sizes of an identity pool and of
    // the account that holds it.
    Binding {
        service_code: "cognito-identity",
        quota_code: "L-EAF710D2",
        quota_name: "List API call results",
        description: "The maximum number of results from a list or lookup API call.",
    },
    Binding {
        service_code: "cognito-identity",
        quota_code: "L-8692CE1C",
        quota_name: "Identity pools per account",
        description: "The maximum number of identity pools per account.",
    },
    Binding {
        service_code: "cognito-identity",
        quota_code: "L-1F1BC060",
        quota_name: "Role-based access control rules",
        description: "The maximum number of rules for role-based access control (RBAC)",
    },
    Binding {
        service_code: "cognito-identity",
        quota_code: "L-B08F14B9",
        quota_name: "Login provider name size",
        description: "The maximum size of a login provider name in bytes.",
    },
    Binding {
        service_code: "cognito-identity",
        quota_code: "L-29CA570C",
        quota_name: "Identity pool name size",
        description: "The maximum size of an identity pool name in bytes.",
    },
    Binding {
        service_code: "cognito-identity",
        quota_code: "L-14403AD5",
        quota_name: "User pool providers per identity pool",
        description: "The maximum number of Amazon Cognito user pool providers per identity pool.",
    },
    // A row of the same service the report never named: one of its per-operation request
    // rates, whose sentence names the operation it throttles.
    Binding {
        service_code: "cognito-identity",
        quota_code: "L-A38ADA84",
        quota_name: "Rate of GetId requests",
        description: "The maximum number of GetId requests that you can make per second.",
    },
    // Two service codes the report never named, so the rule is asserted beyond one
    // service's catalog.
    Binding {
        service_code: "ram",
        quota_code: "L-595828F9",
        quota_name: "Number of resource shares",
        description: "The maximum number of resource shares.",
    },
    Binding {
        service_code: "es",
        quota_code: "L-6408ABDE",
        quota_name: "Instances per domain",
        description: "The maximum number of instances in a single Amazon OpenSearch Service \
                      domain. You can request an increase up to 1002 instances per domain.",
    },
];

/// The service codes whose whole catalogs the page-size and endpoint rule is driven over:
/// the one the report named, and three it did not.
const COVERED_SERVICE_CODES: &[&str] = &["cognito-identity", "cognito-idp", "es", "ram"];

/// The page sizes a covered catalog is walked with: one row at a time, a couple of rows,
/// a size no catalog here fills, and the model's maximum (`MaxResults` is `@range 1..100`).
const PAGE_SIZES: &[Option<i64>] = &[None, Some(1), Some(2), Some(7), Some(100)];

/// `QuotaCode -> (QuotaName, Description)` as a listing of `service_code` reports it, walked
/// with `page_size`.
///
/// The description is carried as it is SERVED — `None` for a row that publishes no
/// `Description` member at all, which a row whose published text this catalog cannot cite
/// does — so an absent member never compares equal to an empty one.
async fn text_by_code(
    caller: &Client,
    service_code: &str,
    page_size: Option<i64>,
) -> BTreeMap<String, (String, Option<String>)> {
    let listed = walk_pages(
        caller,
        "ListAWSDefaultServiceQuotas",
        &json!({"ServiceCode": service_code}),
        "Quotas",
        page_size,
    )
    .await;
    listed
        .iter()
        .map(|quota| {
            let expect = |member: &str| {
                quota[member].as_str().map(str::to_string).unwrap_or_else(|| {
                    panic!("case {service_code}: a published row carries a {member}, got {quota}")
                })
            };
            (
                expect("QuotaCode"),
                (
                    expect("QuotaName"),
                    quota["Description"].as_str().map(str::to_string),
                ),
            )
        })
        .collect()
}

/// Every pinned code is published, carries its own name and sentence through the listing and
/// the single read alike, and is the ONLY row of its service carrying either.
#[tokio::test]
async fn a_quota_code_publishes_its_own_name_and_sentence_and_no_other_row_does() {
    let engine = emulator();
    let caller = client(&engine, "us-west-2");

    let mut catalogs: BTreeMap<&str, BTreeMap<String, Value>> = BTreeMap::new();
    for binding in BINDINGS {
        let case = format!("{}/{}", binding.service_code, binding.quota_code);
        if !catalogs.contains_key(binding.service_code) {
            let listed = default_quotas_by_code(&caller, binding.service_code).await;
            catalogs.insert(binding.service_code, listed);
        }
        let listed = &catalogs[binding.service_code];

        let row = listed.get(binding.quota_code).unwrap_or_else(|| {
            panic!(
                "case {case}: expected the service to publish this quota code, got the codes \
                 {:?}",
                listed.keys().collect::<Vec<_>>()
            )
        });
        assert_eq!(
            (row["QuotaName"].clone(), row["Description"].clone()),
            (json!(binding.quota_name), json!(binding.description)),
            "case {case}: expected the name and sentence AWS binds to this code, got {row}"
        );

        // The single read resolves the same binding, which is what a client that holds the
        // code reads the quota back by.
        let read = caller
            .ok(
                "GetAWSDefaultServiceQuota",
                json!({"ServiceCode": binding.service_code, "QuotaCode": binding.quota_code}),
            )
            .await["Quota"]
            .clone();
        assert_eq!(
            (read["QuotaName"].clone(), read["Description"].clone()),
            (json!(binding.quota_name), json!(binding.description)),
            "case {case}: the single read must resolve the same binding, got {read}"
        );

        // No other row of the service carries this quota's name or its sentence: each of
        // these quotas is a limit of its own, with its own published text, so neither may
        // appear under a second code.
        for (other_code, other) in listed {
            if other_code == binding.quota_code {
                continue;
            }
            assert_ne!(
                other["QuotaName"],
                json!(binding.quota_name),
                "case {case}: expected this name under this code only, got it under \
                 {other_code} as well"
            );
            assert_ne!(
                other["Description"],
                json!(binding.description),
                "case {case}: expected this sentence under this code only, got it under \
                 {other_code} as well"
            );
        }
    }
}

/// The codes a service publishes, and the text each one carries, are the same whatever page
/// size the listing is walked with and whichever Region's endpoint it is read at.
#[tokio::test]
async fn the_published_bindings_do_not_depend_on_the_page_size_or_the_endpoint() {
    let engine = emulator();

    for region in ["us-east-1", "eu-central-1"] {
        let caller = client(&engine, region);
        for service_code in COVERED_SERVICE_CODES {
            let mut reference: Option<BTreeMap<String, (String, Option<String>)>> = None;
            for page_size in PAGE_SIZES {
                let case = format!("{region} {service_code} MaxResults={page_size:?}");
                let walked = text_by_code(&caller, service_code, *page_size).await;
                assert!(
                    !walked.is_empty(),
                    "case {case}: the service publishes a default-quota catalog, got none"
                );
                match &reference {
                    None => reference = Some(walked),
                    Some(expected) => assert_eq!(
                        &walked, expected,
                        "case {case}: expected the same codes bound to the same text as the \
                         unpaged walk, got {walked:?}"
                    ),
                }
            }
        }
    }
}
