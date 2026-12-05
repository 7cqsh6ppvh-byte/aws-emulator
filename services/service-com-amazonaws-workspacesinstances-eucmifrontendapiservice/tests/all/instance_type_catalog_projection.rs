// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the PROJECTION `ListInstanceTypes` performs, over the wire this
//! service really speaks (awsJson1_0, `POST /`,
//! `X-Amz-Target: EUCMIFrontendAPIService.ListInstanceTypes`).
//!
//! The rule under test: the operation projects the service's WHOLE supported
//! instance-type catalog, so its `@required` `InstanceTypes` collection carries an entry
//! for every `<family>.<size>` name Amazon EC2 publishes a supported family at — every
//! size of it, not a sample — each entry carrying the complete set of
//! (billing mode, platform image, tenancy) combinations that type supports, and no
//! filter or page bound the model admits turns that projection into nothing.
//!
//! Where the sibling suites sample, this one does not: `instance_type_catalog_published_sizes`
//! pins the ladders of a chosen set of families, `instance_type_configuration_completeness`
//! the platform set of an entry, `instance_type_catalog` the filter and the paging against
//! this crate's own catalog, and `catalog_fidelity` the documented families. This suite
//! measures EVERY family the wire reports against an INDEPENDENT source — the EC2 API's
//! own modelled `InstanceType` enumeration, which this workspace ships as the EC2 service
//! crate's generated value list — so a projection that drops a family's sizes, or drops the
//! whole catalog, fails here whichever family it is; and it checks the `@required`
//! collection over every filter combination the model's three value lists allow and over
//! the page bounds `ListInstanceTypesMaxResults` (`range 1..600`) admits.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use service_com_amazonaws_workspacesinstances_eucmifrontendapiservice as wsinst;
use smithy_server_runtime::MultiServiceRouter;
use wsinst::ops::types::{
    BILLING_MODE_VALUES, INSTANCE_CONFIGURATION_TENANCY_ENUM_VALUES, PLATFORM_TYPE_ENUM_VALUES,
};

use crate::workspace_instance_lifecycle::{ok, router};

/// One configuration combination, as the wire reports it: billing mode, platform image,
/// tenancy.
type Combination = (String, String, String);

/// The modelled maximum page of `ListInstanceTypesMaxResults` (`@range min 1 max 600`,
/// from `smithy_query(query="operation",operation="ListInstanceTypes")`).
const MODELLED_MAX_RESULTS: i64 = 600;

/// Families spanning what the membership rule generalises over, each of which must be
/// reported at its whole published ladder.
///
/// SOURCE: the instance families AWS documents as supported for WorkSpaces Instances.
/// The rows differ along generation (fifth through eighth), vendor (Intel, AMD) and
/// ladder shape — burstable, `-flex`, high-frequency, dense storage, high memory,
/// graphics — and none of them is the family the issue behind this suite cited (`c5`):
/// a projection that answers only the cited family fails here.
const FAMILIES_SPANNING_THE_CATALOG: &[(&str, &str)] = &[
    ("burstable, fifth generation Intel", "t3"),
    ("burstable, fifth generation AMD", "t3a"),
    ("general purpose with local storage", "m5ad"),
    ("general purpose, high frequency", "m5zn"),
    ("general purpose, sixth generation Intel", "m6idn"),
    ("general purpose, seventh generation flex", "m7i-flex"),
    ("general purpose, eighth generation AMD", "m8a"),
    ("compute optimised, fifth generation AMD", "c5ad"),
    ("compute optimised, sixth generation Intel", "c6id"),
    ("compute optimised, eighth generation flex", "c8i-flex"),
    ("memory optimised with network optimisation", "r5dn"),
    ("memory optimised, sixth generation Intel", "r6idn"),
    ("memory optimised, high frequency", "r7iz"),
    ("memory optimised, eighth generation Intel", "r8i"),
    ("high memory", "x2iedn"),
    ("high frequency", "z1d"),
    ("dense storage", "d3en"),
    ("storage optimised, NVMe", "i3en"),
    ("storage optimised, ninth generation", "i7ie"),
    ("graphics, AMD", "g4ad"),
    ("graphics, NVIDIA L40S", "g6e"),
];

/// Whether `size` names a bare-metal size.
///
/// A WorkSpace Instance is a managed EC2 instance rather than a dedicated host, so the
/// catalog leaves these out — and a `metal-48xl` name does not even satisfy the modelled
/// `InstanceType` pattern `^([a-z0-9-]+)\.([a-z0-9]+)$`.
fn is_bare_metal(size: &str) -> bool {
    size == "metal" || size.starts_with("metal-")
}

/// The sizes Amazon EC2 publishes `family` at, read from the EC2 API's own modelled
/// `InstanceType` enumeration (`smithy_query(query="shape",shape="InstanceType")` against
/// the EC2 service model in this workspace), bare metal and any name outside the modelled
/// `InstanceType` pattern excluded.
fn published_ladder(family: &str) -> BTreeSet<&'static str> {
    ec2::ops::types::INSTANCE_TYPE_VALUES
        .iter()
        .filter_map(|name| {
            let (published_family, size) = name.split_once('.')?;
            (published_family == family
                && !is_bare_metal(size)
                && !size.is_empty()
                && size
                    .chars()
                    .all(|character| character.is_ascii_lowercase() || character.is_ascii_digit()))
            .then_some(size)
        })
        .collect()
}

/// One `ListInstanceTypes` page: the entries it reports and the token the next page
/// resumes at.
fn page_of(payload: &Value) -> (Vec<(String, Vec<Combination>)>, Option<String>) {
    let entries = payload["InstanceTypes"]
        .as_array()
        .unwrap_or_else(|| panic!("ListInstanceTypes reported no InstanceTypes member: {payload}"))
        .iter()
        .map(|entry| {
            let name = entry["InstanceType"]
                .as_str()
                .unwrap_or_else(|| panic!("an InstanceTypeInfo carries no InstanceType: {entry}"))
                .to_string();
            let combinations = entry["SupportedInstanceConfigurations"]
                .as_array()
                .unwrap_or_else(|| {
                    panic!("{name} carries no SupportedInstanceConfigurations: {entry}")
                })
                .iter()
                .map(|configuration| {
                    let member = |field: &str| {
                        configuration[field]
                            .as_str()
                            .unwrap_or_else(|| {
                                panic!(
                                    "a SupportedInstanceConfiguration of {name} omits {field}: \
                                     {configuration}"
                                )
                            })
                            .to_string()
                    };
                    (
                        member("BillingMode"),
                        member("PlatformType"),
                        member("Tenancy"),
                    )
                })
                .collect();
            (name, combinations)
        })
        .collect();
    let token = payload
        .get("NextToken")
        .and_then(Value::as_str)
        .map(str::to_string);
    (entries, token)
}

/// Every entry `ListInstanceTypes` reports for `request`, following `NextToken` to the
/// end so a short page cannot be read as the whole catalog.
async fn reported(router: &MultiServiceRouter, request: Value) -> Vec<(String, Vec<Combination>)> {
    let mut all = Vec::new();
    let mut request = request;
    loop {
        let (entries, token) = page_of(&ok(router, "ListInstanceTypes", request.clone()).await);
        all.extend(entries);
        match token {
            Some(token) => request["NextToken"] = json!(token),
            None => return all,
        }
    }
}

/// The reported sizes, grouped by the family part of each `<family>.<size>` name.
fn ladders(entries: &[(String, Vec<Combination>)]) -> BTreeMap<String, BTreeSet<String>> {
    let mut by_family: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (name, _) in entries {
        let (family, size) = name
            .split_once('.')
            .unwrap_or_else(|| panic!("case {name:?}: a reported name must be <family>.<size>"));
        by_family
            .entry(family.to_string())
            .or_default()
            .insert(size.to_string());
    }
    by_family
}

/// Rule: a supported family is projected at EVERY size Amazon EC2 publishes it at, so the
/// catalog read answers the whole supported set rather than a sample of it — and the
/// `@required` collection is never empty.
#[tokio::test]
async fn every_catalogued_family_is_reported_at_every_published_size() {
    let router = router();
    let entries = reported(&router, json!({})).await;

    assert!(
        !entries.is_empty(),
        "case \"the whole catalog\": ListInstanceTypes must project the service's supported \
         instance types, got an empty InstanceTypes collection"
    );

    let reported_ladders = ladders(&entries);
    for (family, sizes) in &reported_ladders {
        let reported_sizes: BTreeSet<&str> = sizes.iter().map(String::as_str).collect();
        let published_sizes = published_ladder(family);
        assert_eq!(
            reported_sizes, published_sizes,
            "case family {family:?}: expected every size Amazon EC2 publishes the family at \
             and no other, got {reported_sizes:?}"
        );
    }

    for (case, family) in FAMILIES_SPANNING_THE_CATALOG {
        let published_sizes = published_ladder(family);
        assert!(
            !published_sizes.is_empty(),
            "case {case:?} ({family:?}): the EC2 instance-type enumeration must publish this \
             family, so the row names a real family rather than a typo"
        );
        let sizes = reported_ladders.get(*family).unwrap_or_else(|| {
            panic!(
                "case {case:?} ({family:?}): a supported family must be reported; the catalog \
                 reported {} families",
                reported_ladders.len()
            )
        });
        let reported_sizes: BTreeSet<&str> = sizes.iter().map(String::as_str).collect();
        assert_eq!(
            reported_sizes, published_sizes,
            "case {case:?} ({family:?}): expected the family's whole published ladder, got \
             {reported_sizes:?}"
        );
    }

    // The projection spans the documented families rather than a handful of them, and the
    // catalog fits the page the modelled maximum admits.
    assert!(
        reported_ladders.len() >= FAMILIES_SPANNING_THE_CATALOG.len(),
        "case \"family count\": expected at least the {} families this table spans, got {}",
        FAMILIES_SPANNING_THE_CATALOG.len(),
        reported_ladders.len()
    );
    assert!(
        entries.len() as i64 <= MODELLED_MAX_RESULTS,
        "case \"catalog size\": the catalog fits one page of the modelled maximum \
         ({MODELLED_MAX_RESULTS}), got {} entries",
        entries.len()
    );

    // Every entry of the catalog — not a sampled few — carries the complete cross product
    // of its dimensions, each combination once: the two modelled billing modes, the seven
    // modelled platform images, and the one or two tenancies the type runs under.
    for (name, combinations) in &entries {
        let distinct: BTreeSet<&Combination> = combinations.iter().collect();
        assert_eq!(
            distinct.len(),
            combinations.len(),
            "case {name:?}: a configuration set reports each combination once, got \
             {combinations:?}"
        );
        let billing_modes: BTreeSet<&str> = combinations
            .iter()
            .map(|(billing_mode, _, _)| billing_mode.as_str())
            .collect();
        let platforms: BTreeSet<&str> = combinations
            .iter()
            .map(|(_, platform, _)| platform.as_str())
            .collect();
        let tenancies: BTreeSet<&str> = combinations
            .iter()
            .map(|(_, _, tenancy)| tenancy.as_str())
            .collect();
        assert_eq!(
            billing_modes.len(),
            BILLING_MODE_VALUES.len(),
            "case {name:?}: expected every modelled billing mode, got {billing_modes:?}"
        );
        assert_eq!(
            platforms.len(),
            PLATFORM_TYPE_ENUM_VALUES.len(),
            "case {name:?}: expected every modelled platform image, got {platforms:?}"
        );
        assert_eq!(
            distinct.len(),
            billing_modes.len() * platforms.len() * tenancies.len(),
            "case {name:?}: expected the complete cross product of {} billing modes × {} \
             platform images × {} tenancies, got {} combinations",
            billing_modes.len(),
            platforms.len(),
            tenancies.len(),
            distinct.len()
        );
    }
}

/// Rule: the projection answers entries under every filter combination and every page
/// bound the model admits — a `@required` collection a client would read as "no instance
/// type is supported" is never the answer to a request the service accepts.
#[tokio::test]
async fn no_filter_or_page_bound_the_model_admits_answers_an_empty_catalog() {
    let router = router();
    let whole = reported(&router, json!({})).await;
    let names: Vec<&str> = whole.iter().map(|(name, _)| name.as_str()).collect();

    // Every combination the model's three value lists allow, asked of the service and
    // checked against the unfiltered answer: the filter keeps the instance types whose own
    // configuration set carries the combination, and drops no other.
    for billing_mode in BILLING_MODE_VALUES {
        for platform_type in PLATFORM_TYPE_ENUM_VALUES {
            for tenancy in INSTANCE_CONFIGURATION_TENANCY_ENUM_VALUES {
                let case = format!("{billing_mode}/{platform_type}/{tenancy}");
                let wanted = (
                    (*billing_mode).to_string(),
                    (*platform_type).to_string(),
                    (*tenancy).to_string(),
                );
                let expected: Vec<&str> = whole
                    .iter()
                    .filter(|(_, combinations)| combinations.contains(&wanted))
                    .map(|(name, _)| name.as_str())
                    .collect();
                let answered = reported(
                    &router,
                    json!({
                        "InstanceConfigurationFilter": {
                            "BillingMode": billing_mode,
                            "PlatformType": platform_type,
                            "Tenancy": tenancy,
                        }
                    }),
                )
                .await;
                let answered_names: Vec<&str> =
                    answered.iter().map(|(name, _)| name.as_str()).collect();
                assert!(
                    !answered_names.is_empty(),
                    "case {case:?}: the service supports this combination, so the filtered \
                     catalog is not empty"
                );
                assert_eq!(
                    answered_names, expected,
                    "case {case:?}: expected the instance types whose configuration set \
                     carries the combination, in catalog order"
                );
            }
        }
    }

    // The page bounds the model admits: the first of `range 1..600`, the last, one below
    // the last and a size in between. No page of a non-empty catalog is empty, and the
    // pages re-assemble the whole catalog in its order.
    for page_size in [1_i64, 97, MODELLED_MAX_RESULTS - 1, MODELLED_MAX_RESULTS] {
        let mut request = json!({ "MaxResults": page_size });
        let mut walked: Vec<String> = Vec::new();
        let mut pages = 0_usize;
        loop {
            let (entries, token) = page_of(&ok(&router, "ListInstanceTypes", request.clone()).await);
            pages += 1;
            assert!(
                !entries.is_empty(),
                "case \"MaxResults {page_size}\", page {pages}: a page of a non-empty catalog \
                 carries entries"
            );
            assert!(
                entries.len() as i64 <= page_size,
                "case \"MaxResults {page_size}\", page {pages}: expected at most {page_size} \
                 entries, got {}",
                entries.len()
            );
            walked.extend(entries.into_iter().map(|(name, _)| name));
            match token {
                Some(token) => request["NextToken"] = json!(token),
                None => break,
            }
        }
        assert_eq!(
            walked, names,
            "case \"MaxResults {page_size}\": paging through the catalog reports every entry \
             of it, once, in its order"
        );
    }

    // A request that names no `MaxResults` is served the page that member's modelled
    // maximum admits, so the whole catalog arrives in one response either way.
    let (unbounded, unbounded_token) = page_of(&ok(&router, "ListInstanceTypes", json!({})).await);
    let (bounded, bounded_token) = page_of(
        &ok(
            &router,
            "ListInstanceTypes",
            json!({ "MaxResults": MODELLED_MAX_RESULTS }),
        )
        .await,
    );
    assert_eq!(
        unbounded.len(),
        bounded.len(),
        "case \"no MaxResults\": an absent page size reports the page the modelled maximum \
         admits"
    );
    assert_eq!(
        (unbounded_token.is_none(), bounded_token.is_none()),
        (true, true),
        "case \"no MaxResults\": the catalog fits that page, so no token is minted"
    );
}
