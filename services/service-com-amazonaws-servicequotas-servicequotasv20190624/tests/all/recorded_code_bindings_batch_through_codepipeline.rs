// SPDX-License-Identifier: CC0-1.0

//! What becomes of a quota a SOURCED `QuotaCode` binding displaced, in the catalogs of
//! `batch`, `cassandra`, `cloudhsm`, `cloudtrail`, `codeartifact`, `codedeploy` and
//! `codepipeline`: it is published under the code that binding vacated, or under no code at
//! all — and never under the code the sourced quota now owns.
//!
//! THE RULE: a `QuotaCode` is the identity of ONE quota, so a quota whose own code no source
//! states is published under NO code rather than under a neighbouring one — minting a code
//! for it would assert an identity AWS never assigned — while every code a catalog does
//! publish keeps resolving a row, because `QuotaCode` is the only key
//! `GetAWSDefaultServiceQuota`, `GetServiceQuota` and `RequestServiceQuotaIncrease` take and
//! a code that resolves to nothing makes a quota the service has look nonexistent.
//!
//! WHICH quota each sourced code names, in whose words and at what ceiling, is owned by
//! `published_bindings_batch_through_codepipeline.rs`, which pins those rows through all
//! three readers of a quota; this suite owns the converse half — that the quota each of
//! those bindings displaced is published under one code or under none, and that no code of
//! the seven catalogs lost its row in the move — so each invariant lives in one place.
//!
//! The table spans what the rule generalises over rather than one service's rows: six
//! displaced quotas across five services, covering a counted account plane, a per-cluster
//! plane, an operation's request rate, a per-package plane, a per-deployment-group plane and
//! a measured timeout; and the resolve-everything loop runs over EVERY code of all seven
//! catalogs rather than over a list.
//!
//! The harness (`client`, `emulator`, `default_quotas_by_code`, `codes_publishing`) is the
//! one `quota_workflow.rs` owns.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::quota_workflow::{client, codes_publishing, default_quotas_by_code, emulator, Client};

/// The quotas a sourced binding DISPLACED, each with the service that must no longer publish
/// it: a quota whose own code no source states is published under no code at all.
///
/// SOURCE: the recorded `ListAWSDefaultServiceQuotas` listing of each service names the
/// quota every one of its codes carries, and none of them carries one of these — the codes
/// these rows had been keyed to name the quotas
/// `published_bindings_batch_through_codepipeline.rs` pins — so each is left with no code of
/// its own.
const DISPLACED: &[(&str, &str)] = &[
    ("batch", "Scheduling policy limit"),
    ("cloudhsm", "Backups per CloudHSM cluster"),
    ("codeartifact", "DeletePackageVersions requests per second"),
    ("codeartifact", "Versions per package"),
    ("codedeploy", "Auto Scaling groups in a deployment group"),
    ("codepipeline", "Maximum timeout for a manual approval action"),
];

/// The quotas a sourced binding displaced INTO a code that binding vacated, with that code:
/// a code whose own published quota no source states carries the row it has carried rather
/// than resolving to nothing.
///
/// SOURCE: none for the binding itself — that is the point of the row. What is asserted is
/// that the code keeps resolving and that the plane it carries is published once.
const VACATED: &[(&str, &str, &str)] = &[
    ("cloudtrail", "L-6826A2E9", "Concurrent queries"),
    ("codepipeline", "L-31A751EC", "Total triggers per pipeline"),
];

/// Every service this suite reads a catalog of.
const SERVICES: &[&str] = &[
    "batch",
    "cassandra",
    "cloudhsm",
    "cloudtrail",
    "codeartifact",
    "codedeploy",
    "codepipeline",
];

/// Every catalog of [`SERVICES`], keyed by `QuotaCode`.
async fn listings(caller: &Client) -> BTreeMap<&'static str, BTreeMap<String, Value>> {
    let mut listings = BTreeMap::new();
    for service_code in SERVICES {
        listings.insert(
            *service_code,
            default_quotas_by_code(caller, service_code).await,
        );
    }
    listings
}

/// A quota a sourced binding displaced is published under NO code: the catalog would
/// otherwise answer a limit under a code that cannot be shown to name it.
#[tokio::test]
async fn a_displaced_quota_is_published_under_no_code() {
    let engine = emulator();
    let caller = client(&engine, "eu-west-1");
    let listings = listings(&caller).await;

    for (service_code, quota_name) in DISPLACED {
        let case = format!("{service_code}/{quota_name}");
        let carrying = codes_publishing(&listings[*service_code], quota_name);
        assert!(
            carrying.is_empty(),
            "case {case}: a quota whose own code no source states is published under no \
             code, got it under {carrying:?}"
        );
    }
}

/// A code a sourced binding VACATED keeps resolving, carrying the plane that binding
/// displaced, and carries it under that one code only.
#[tokio::test]
async fn a_vacated_code_keeps_the_plane_the_sourced_binding_displaced() {
    let engine = emulator();
    let caller = client(&engine, "us-east-2");
    let listings = listings(&caller).await;

    for (service_code, quota_code, quota_name) in VACATED {
        let case = format!("{service_code}/{quota_code}");
        let listed = listings[*service_code].get(*quota_code).unwrap_or_else(|| {
            panic!("case {case}: every code this catalog publishes keeps a row, got none")
        });
        assert_eq!(
            listed["QuotaName"],
            json!(quota_name),
            "case {case}: expected the plane this code carries, got {listed}"
        );
        let carrying = codes_publishing(&listings[*service_code], quota_name);
        assert_eq!(
            carrying,
            vec![quota_code],
            "case {case}: the plane this code carries is published under one code only, got \
             it under {carrying:?}"
        );
    }
}

/// Every code these seven catalogs publish keeps resolving THE SAME row the listing carries:
/// rebinding a quota moves it between codes without leaving a code that resolves to nothing
/// or to a different row than the listing published.
///
/// The per-service row count and each row's sentence are owned by
/// `default_catalogs_batch_through_codepipeline.rs`, which pins them exactly; what is
/// asserted here is the listing-to-single-read equality over EVERY published code.
#[tokio::test]
async fn every_published_code_of_these_catalogs_keeps_its_row() {
    let engine = emulator();
    let caller = client(&engine, "ap-south-1");
    let listings = listings(&caller).await;

    for service_code in SERVICES {
        let listing = &listings[*service_code];
        for (code, listed) in listing {
            let case = format!("{service_code}/{code}");
            let read = caller
                .ok(
                    "GetAWSDefaultServiceQuota",
                    json!({"ServiceCode": service_code, "QuotaCode": code}),
                )
                .await["Quota"]
                .clone();
            assert_eq!(
                &read, listed,
                "case {case}: every published code resolves the row the listing carries, got \
                 {read}"
            );
        }
    }
}
