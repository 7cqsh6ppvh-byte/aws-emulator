// SPDX-License-Identifier: CC0-1.0

//! The application-provider catalog's PUBLISHED icons, end to end over the `awsJson1_1`
//! wire: `ListApplicationProviders` and `DescribeApplicationProvider` report where a client
//! fetches an entry's portal icon.
//!
//! The rules under test:
//!
//! 1. `DisplayData$IconUrl` is the entry's portal icon on the STATIC ASSET HOST IAM
//!    Identity Center publishes every catalog provider's icon from:
//!    `https://static.global.sso.amazonaws.com/app-<asset id>/icons/default.png`, where the
//!    host and the `icons/default.png` suffix are fixed text and the asset segment is the
//!    entry's own published asset id. It is reported for every entry of the catalog, on both
//!    reads, inside the member's modelled bounds (`smithy_query(query="shape",
//!    shape="DisplayData")` — `DisplayName` 1..100, `IconUrl` 1..768 matching
//!    `^(http|https)://.*$`, `Description` 1..128).
//! 2. Two entries differ in the asset segment alone, an entry whose published asset id the
//!    catalog records is reported under THAT id, and an entry's address is the same on every
//!    read: the address is the catalog's data, not something a read composes from the request
//!    it answers — two reads that reach this emulator differently report one address.
//! 3. The catalog is published in its OWN order, and the enumeration reports it in that
//!    order: the entry at a given position is the same entry on every call, and the
//!    discover-then-inspect flow — enumerate, then describe the ARN the enumeration
//!    reported — comes back with THAT entry, member for member, through the one projection
//!    both reads share.
//!
//! The tables span what the rules generalise over: every entry of the catalogue (read from
//! the crate so the test tracks it rather than restating it), entries whose published asset
//! id the catalogue records and entries whose asset id is derived from their own id, both id
//! forms (`catalog/<Name>` and a service slug), the positions a client picks an entry by
//! (the head of the catalogue and the last entry of a page), and entries the recorded cases
//! cite (`custom`, `catalog/Statuspage`, `glue`) beside entries they do not
//! (`catalog/AdobeConnect`, `catalog/Zoom`, `athena`).
//!
//! Every call goes through `MultiServiceRouter::dispatch`, so the modelled constraints and
//! the `X-Amz-Target` routing are exercised rather than bypassed. The harness is the one
//! `ssoadmin_permission_sets.rs` owns.

use serde_json::{json, Value};
use service_com_amazonaws_ssoadmin_swbexternalservice::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::ssoadmin_permission_sets::{call, router};

/// The members a listed entry and a described provider must agree on: one catalog, two
/// projections.
const PROVIDER_MEMBERS: &[&str] = &[
    "ApplicationProviderArn",
    "FederationProtocol",
    "DisplayData",
    "ResourceServerConfig",
];

/// The ARN of the built-in provider `id` in the partition the emulator serves.
fn provider_arn(id: &str) -> String {
    format!("arn:aws:sso::aws:applicationProvider/{id}")
}

/// The address a catalog entry's icon is published at, stated from the published form's own
/// fixed parts and the entry's asset id — so the expectation is that form and not the
/// crate's builder compared against itself.
fn published_icon_url(asset_id: &str) -> String {
    format!(
        "https://{}/app-{asset_id}/icons/default.png",
        state::PROVIDER_ICON_ASSET_HOST
    )
}

/// One `DescribeApplicationProvider` call: `(status, body)`.
async fn describe(router: &MultiServiceRouter, arn: &str) -> (u16, Value) {
    call(
        router,
        "DescribeApplicationProvider",
        &json!({"ApplicationProviderArn": arn}),
    )
    .await
}

/// One page of `ListApplicationProviders`, `MaxResults` entries at a time when one is
/// named.
async fn list_page(router: &MultiServiceRouter, max_results: Option<i64>) -> Vec<Value> {
    let mut request = json!({});
    if let Some(size) = max_results {
        request["MaxResults"] = json!(size);
    }
    let (status, body) = call(router, "ListApplicationProviders", &request).await;
    assert_eq!(
        status, 200,
        "case {max_results:?}: ListApplicationProviders expected 200, got {status} {body}"
    );
    body["ApplicationProviders"]
        .as_array()
        .unwrap_or_else(|| panic!("case {max_results:?}: no ApplicationProviders in {body}"))
        .clone()
}

/// Every entry of the catalog, by paging the enumeration to its end.
async fn list_all(router: &MultiServiceRouter) -> Vec<Value> {
    let mut entries: Vec<Value> = Vec::new();
    let mut next_token: Option<String> = None;
    loop {
        let mut request = json!({});
        if let Some(token) = next_token.as_deref() {
            request["NextToken"] = json!(token);
        }
        let (status, body) = call(router, "ListApplicationProviders", &request).await;
        assert_eq!(
            status, 200,
            "ListApplicationProviders expected 200, got {status} {body}"
        );
        entries.extend(
            body["ApplicationProviders"]
                .as_array()
                .unwrap_or_else(|| panic!("no ApplicationProviders in {body}"))
                .iter()
                .cloned(),
        );
        assert!(
            entries.len() <= state::BUILT_IN_APPLICATION_PROVIDERS.len(),
            "paging must not report more than the catalog, got {} entries",
            entries.len()
        );
        match body["NextToken"].as_str() {
            Some(token) => next_token = Some(token.to_string()),
            None => break,
        }
    }
    entries
}

/// RULE 1 — over EVERY entry of the catalog, on both reads: `IconUrl` is the entry's icon on
/// the published static asset host, under the entry's own asset id, inside the member's
/// modelled bounds.
#[tokio::test]
async fn every_entry_reports_its_icon_on_the_published_asset_host() {
    let router = router();
    let listed = list_all(&router).await;
    let mut recorded_asset_ids = 0usize;
    let mut derived_asset_ids = 0usize;

    for provider in state::BUILT_IN_APPLICATION_PROVIDERS {
        let case = provider.id;
        let arn = provider_arn(case);
        match provider.published_icon_asset_id {
            Some(_) => recorded_asset_ids += 1,
            None => derived_asset_ids += 1,
        }
        let entry = listed
            .iter()
            .find(|entry| entry["ApplicationProviderArn"].as_str() == Some(arn.as_str()))
            .unwrap_or_else(|| panic!("case {case:?}: the enumeration must list {arn}"));
        let (status, described) = describe(&router, &arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeApplicationProvider expected 200, got {status} {described}"
        );

        let expected = published_icon_url(&provider.icon_asset_id());
        for read in [&entry["DisplayData"], &described["DisplayData"]] {
            assert_eq!(
                read["IconUrl"].as_str(),
                Some(expected.as_str()),
                "case {case:?}: expected the IconUrl {expected:?}, got {read}"
            );
            assert!(
                (1..=768).contains(&expected.chars().count()) && expected.starts_with("https://"),
                "case {case:?}: an IconUrl is 1..768 characters matching \
                 ^(http|https)://.*$, got {expected:?}"
            );
            // Whatever the icon, the rest of the display data is the record's own.
            assert_eq!(
                read["DisplayName"].as_str(),
                Some(provider.display_name),
                "case {case:?}: expected DisplayName {:?}, got {read}",
                provider.display_name
            );
            assert_eq!(
                read["Description"].as_str(),
                Some(provider.description().as_str()),
                "case {case:?}: expected Description {:?}, got {read}",
                provider.description()
            );
        }
    }

    // The table really did span both kinds of asset id.
    assert!(
        recorded_asset_ids > 0,
        "the catalog must record a published asset id for at least one entry, got \
         {recorded_asset_ids}"
    );
    assert!(
        derived_asset_ids > 0,
        "the catalog must derive the asset id of at least one entry, got {derived_asset_ids}"
    );
}

/// RULE 2 — the asset segment is the only part of an icon address that differs between two
/// entries, an entry whose published asset id the catalogue records is reported under THAT
/// id, and two reads report the identical addresses.
///
/// The rows are every entry of the catalogue, over the addresses the enumeration reports.
#[tokio::test]
async fn an_icon_address_differs_between_entries_in_its_asset_segment_alone() {
    let router = router();
    let listed = list_all(&router).await;
    let mut asset_ids: Vec<String> = Vec::new();

    for entry in &listed {
        let arn = entry["ApplicationProviderArn"].as_str().unwrap_or_default();
        let icon_url = entry["DisplayData"]["IconUrl"]
            .as_str()
            .unwrap_or_else(|| panic!("case {arn:?}: expected a reported IconUrl, got {entry}"));
        let record = state::built_in_application_provider(arn)
            .unwrap_or_else(|| panic!("case {arn:?}: the catalog must hold {arn}"));
        let asset_id = record.icon_asset_id();
        assert_eq!(
            icon_url,
            published_icon_url(&asset_id),
            "case {arn:?}: expected the entry's own asset segment, got {icon_url:?}"
        );
        if let Some(published) = record.published_icon_asset_id {
            assert_eq!(
                asset_id, published,
                "case {arn:?}: an entry whose published asset id the catalog records must be \
                 reported under it, got {icon_url:?}"
            );
        }
        assert!(
            !asset_ids.contains(&asset_id),
            "case {arn:?}: every entry must be published under an asset of its own, got \
             {asset_id:?} twice"
        );
        asset_ids.push(asset_id);
    }

    assert!(
        asset_ids.len() > 1,
        "the catalogue must report more than one icon address for this rule to be observable, \
         got {}",
        asset_ids.len()
    );
    // Two reads report the identical addresses: the asset id is the catalogue's data, not
    // something a read invents or composes from the request it answers.
    let again = list_all(&router).await;
    assert_eq!(
        listed, again,
        "two reads of the catalogue must report the identical icon addresses"
    );
}

/// RULE 2 — the entries the recorded cases cite and entries they do not, described one by
/// one: each comes back with its own published address, and a second describe of the same
/// entry reports the same one.
///
/// The rows span both id forms, an Amazon Web Services managed provider, the custom provider
/// and pre-integrated catalog applications, and both kinds of asset id.
#[tokio::test]
async fn a_described_entry_reports_its_own_published_icon_address() {
    let router = router();
    let mut addresses: Vec<String> = Vec::new();

    for id in [
        "custom",
        "catalog/Statuspage",
        "glue",
        "catalog/AdobeConnect",
        "catalog/Zoom",
        "athena",
    ] {
        let arn = provider_arn(id);
        let record = state::built_in_application_provider(&arn)
            .unwrap_or_else(|| panic!("case {id:?}: the catalog must hold {id}"));
        let expected = published_icon_url(&record.icon_asset_id());

        for read in ["first read", "second read"] {
            let (status, described) = describe(&router, &arn).await;
            assert_eq!(
                status, 200,
                "case {id:?} {read}: DescribeApplicationProvider expected 200, got {status} \
                 {described}"
            );
            for display_data in [
                &described["DisplayData"],
                &described["ApplicationProvider"]["DisplayData"],
            ] {
                assert_eq!(
                    display_data["IconUrl"].as_str(),
                    Some(expected.as_str()),
                    "case {id:?} {read}: expected the published IconUrl {expected:?}, got \
                     {display_data}"
                );
            }
        }

        assert!(
            !addresses.contains(&expected),
            "case {id:?}: each entry must report an address of its own, got {expected:?} twice"
        );
        addresses.push(expected);
    }

    assert!(
        addresses.len() > 1,
        "the rows must cover more than one entry for the per-entry rule to be observable, \
         got {}",
        addresses.len()
    );
}

/// RULE 3 — the enumeration reports the catalog in the catalog's own published order, and
/// describing the ARN a position reported comes back with THAT entry: the
/// discover-then-inspect flow. The rows are the positions a client picks an entry by.
#[tokio::test]
async fn a_listed_position_round_trips_through_describe() {
    let router = router();
    let catalog = state::BUILT_IN_APPLICATION_PROVIDERS;
    assert!(
        catalog.len() > 3,
        "the catalog must hold more than three entries for the position rows to differ"
    );

    // A page of the first entries, and a page of one: the position a client reads an entry
    // from must name the same entry whatever the page size.
    let head = list_page(&router, Some(6)).await;
    let single = list_page(&router, Some(1)).await;
    assert_eq!(
        single.first(),
        head.first(),
        "the first entry of the catalog is the same entry whatever the page size, got {:?} \
         vs {:?}",
        single.first(),
        head.first()
    );

    for (index, entry) in head.iter().enumerate() {
        let expected = &catalog[index];
        let arn = provider_arn(expected.id);
        assert_eq!(
            entry["ApplicationProviderArn"].as_str(),
            Some(arn.as_str()),
            "case {index}: the enumeration reports the catalog's own order, so position \
             {index} is {arn}, got {entry}"
        );

        let (status, described) = describe(&router, &arn).await;
        assert_eq!(
            status, 200,
            "case {index}: DescribeApplicationProvider expected 200, got {status} {described}"
        );
        for member in PROVIDER_MEMBERS {
            assert_eq!(
                entry[*member], described[*member],
                "case {index}: member {member} of the listed entry must be the described \
                 one, got {:?} vs {:?}",
                entry[*member], described[*member]
            );
        }
        assert_eq!(
            described["FederationProtocol"].as_str(),
            Some(expected.federation_protocol),
            "case {index}: expected the record's FederationProtocol {:?}, got {described}",
            expected.federation_protocol
        );
    }

    // Reading the catalog twice reports the identical order: the order is data, not
    // something a read imposes.
    let again = list_page(&router, Some(6)).await;
    assert_eq!(
        head, again,
        "two reads of the catalog must report the identical entries in the identical order"
    );
}
