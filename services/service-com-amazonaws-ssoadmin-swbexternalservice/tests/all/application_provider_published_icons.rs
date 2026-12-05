// SPDX-License-Identifier: CC0-1.0

//! The application-provider catalog's PUBLISHED icons, end to end over the `awsJson1_1`
//! wire: `ListApplicationProviders` and `DescribeApplicationProvider` report where a client
//! fetches an entry's portal icon.
//!
//! The rules under test:
//!
//! 1. `DisplayData$IconUrl` is the icon of the entry's OWN published asset on the static
//!    asset host IAM Identity Center publishes a catalog provider's icon from:
//!    `https://static.global.sso.amazonaws.com/app-<asset id>/icons/default.png`, where the
//!    host and the `icons/default.png` suffix are fixed text and the asset segment is the
//!    asset id the catalog record carries. It is reported for exactly the entries whose
//!    published asset id the catalog records, on both reads, and is ABSENT on every entry it
//!    records none for — the member is optional (`smithy_query(query="shape",
//!    shape="DisplayData")` — `DisplayName` 1..100, `IconUrl` 1..768 matching
//!    `^(http|https)://.*$`, `Description` 1..128) and its presence is itself data.
//! 2. Two entries differ in the asset segment alone, an entry whose published asset id the
//!    catalogue records is reported under THAT id, and an entry's address is the same on every
//!    read: the address is the catalog's data, not something a read composes from the request
//!    it answers or from the entry it reports — two reads that reach this emulator differently
//!    report one address.
//! 3. The catalog is published in its OWN order, and the enumeration reports it in that
//!    order: the entry at a given position is the same entry on every call, and the
//!    discover-then-inspect flow — enumerate, then describe the ARN the enumeration
//!    reported — comes back with THAT entry, member for member, through the one projection
//!    both reads share.
//!
//! The tables span what the rules generalise over: every entry of the catalogue (read from
//! the crate so the test tracks it rather than restating it), entries whose published asset
//! id the catalogue records and entries it records none for, both id forms
//! (`catalog/<Name>` and a service slug), the positions a client picks an entry by
//! (the head of the catalogue and the last entry of a page), and entries the recorded cases
//! cite (`custom`, `catalog/Statuspage`, `glue`, `athena`) beside entries they do not
//! (`catalog/AdobeConnect`, `catalog/Zoom`).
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

/// The HEAD of the published catalog: the ARN id of each entry, in the order IAM Identity
/// Center publishes them, with the asset id it publishes that entry's portal icon under
/// where the published catalog names one and `None` where it does not.
///
/// SOURCE: recorded behavior — the model carries no catalog at all
/// (`smithy_query(query="shape",shape="ApplicationProviderArn")` is a pattern and
/// `ApplicationProvider` only the per-entry structure), so the membership, the order and
/// each entry's asset id are the service's own published data; these are the entries the
/// recorded `ListApplicationProviders` page reports first. An entry the recording names no
/// asset id for is reported with no `IconUrl` at all rather than under one derived from the
/// entry.
const PUBLISHED_HEAD: &[(&str, Option<&str>)] = &[
    ("catalog/Statuspage", Some("d77638588eff9057")),
    ("catalog/DuoNetworkGateway", None),
    ("catalog/DruvaInSync", None),
    ("glue", Some("f6f06139684c6ff5")),
    ("catalog/AdobeConnect", None),
    ("catalog/CMNTY", None),
    ("catalog/Dmarcian", Some("e033e0abe6cf11d2")),
    ("catalog/Buildkite", None),
    ("athena", Some("ef2b73498322a6ec")),
];

/// The access scopes the published catalog reports on an entry's resource server:
/// `(provider id, scope name, DetailedTitle, LongDescription)`.
///
/// SOURCE: recorded behavior — a scope's consent text is published per scope (the model
/// gives `ResourceServerScopeDetails` only the two 1..128 members:
/// `smithy_query(query="shape",shape="ResourceServerScopeDetails")`), and these are the
/// texts the recorded catalog reports for these two scopes.
const PUBLISHED_SCOPES: &[(&str, &str, &str, &str)] = &[
    (
        "athena",
        "athena:workgroup:read_write",
        "Details on make workgroup related request to Amazon Athena",
        "Read/Write action to the Amazon Athena WorkGroup",
    ),
    (
        "glue",
        "glue:read_write",
        "Permission to propagate trusted user-identity to Glue",
        "Enable trusted-identity propagation support in Glue",
    ),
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

/// RULE 1 — over EVERY entry of the catalog, on both reads: `IconUrl` is the icon of the
/// entry's own published asset, reported for exactly the entries whose asset id the catalog
/// records and absent on the others, inside the member's modelled bounds.
#[tokio::test]
async fn every_entry_reports_the_icon_of_its_own_published_asset() {
    let router = router();
    let listed = list_all(&router).await;
    let mut recorded_asset_ids = 0usize;
    let mut unrecorded_asset_ids = 0usize;

    for provider in state::BUILT_IN_APPLICATION_PROVIDERS {
        let case = provider.id;
        let arn = provider_arn(case);
        let entry = listed
            .iter()
            .find(|entry| entry["ApplicationProviderArn"].as_str() == Some(arn.as_str()))
            .unwrap_or_else(|| panic!("case {case:?}: the enumeration must list {arn}"));
        let (status, described) = describe(&router, &arn).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeApplicationProvider expected 200, got {status} {described}"
        );

        let expected = provider.published_icon_asset_id.map(published_icon_url);
        match &expected {
            Some(_) => recorded_asset_ids += 1,
            None => unrecorded_asset_ids += 1,
        }
        for read in [&entry["DisplayData"], &described["DisplayData"]] {
            match expected.as_deref() {
                Some(address) => {
                    assert_eq!(
                        read["IconUrl"].as_str(),
                        Some(address),
                        "case {case:?}: expected the IconUrl {address:?}, got {read}"
                    );
                    assert!(
                        (1..=768).contains(&address.chars().count())
                            && address.starts_with("https://"),
                        "case {case:?}: an IconUrl is 1..768 characters matching \
                         ^(http|https)://.*$, got {address:?}"
                    );
                }
                None => assert_eq!(
                    read["IconUrl"],
                    Value::Null,
                    "case {case:?}: the catalog records no published asset for this entry, so \
                     no IconUrl may be reported, got {read}"
                ),
            }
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

    // The table really did span both kinds of entry.
    assert!(
        recorded_asset_ids > 0,
        "the catalog must record a published asset id for at least one entry, got \
         {recorded_asset_ids}"
    );
    assert!(
        unrecorded_asset_ids > 0,
        "the catalog must record no asset id for at least one entry, got \
         {unrecorded_asset_ids}"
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
    let mut asset_ids: Vec<&str> = Vec::new();

    for entry in &listed {
        let arn = entry["ApplicationProviderArn"].as_str().unwrap_or_default();
        let record = state::built_in_application_provider(arn)
            .unwrap_or_else(|| panic!("case {arn:?}: the catalog must hold {arn}"));
        let Some(asset_id) = record.published_icon_asset_id else {
            assert_eq!(
                entry["DisplayData"]["IconUrl"],
                Value::Null,
                "case {arn:?}: an entry whose published asset id the catalog does not record \
                 reports no address, got {entry}"
            );
            continue;
        };
        let icon_url = entry["DisplayData"]["IconUrl"]
            .as_str()
            .unwrap_or_else(|| panic!("case {arn:?}: expected a reported IconUrl, got {entry}"));
        assert_eq!(
            icon_url,
            published_icon_url(asset_id),
            "case {arn:?}: expected the entry's own asset segment, got {icon_url:?}"
        );
        assert!(
            icon_url.contains(asset_id),
            "case {arn:?}: an entry whose published asset id the catalog records must be \
             reported under it, got {icon_url:?}"
        );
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
/// one: each comes back with its own published address — or with none, where the catalogue
/// records no asset for it — and a second describe of the same entry reports the same thing.
///
/// The rows span both id forms, an Amazon Web Services managed provider, the custom provider
/// and pre-integrated catalog applications, and both kinds of entry.
#[tokio::test]
async fn a_described_entry_reports_its_own_published_icon_address() {
    let router = router();
    let mut addresses: Vec<String> = Vec::new();
    let mut without_an_asset = 0usize;

    for id in [
        "custom",
        "catalog/Statuspage",
        "glue",
        "athena",
        "catalog/AdobeConnect",
        "catalog/Zoom",
    ] {
        let arn = provider_arn(id);
        let record = state::built_in_application_provider(&arn)
            .unwrap_or_else(|| panic!("case {id:?}: the catalog must hold {id}"));
        let expected = record.published_icon_asset_id.map(published_icon_url);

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
                match expected.as_deref() {
                    Some(address) => assert_eq!(
                        display_data["IconUrl"].as_str(),
                        Some(address),
                        "case {id:?} {read}: expected the published IconUrl {address:?}, got \
                         {display_data}"
                    ),
                    None => assert_eq!(
                        display_data["IconUrl"],
                        Value::Null,
                        "case {id:?} {read}: the catalog records no published asset for this \
                         entry, so no IconUrl may be reported, got {display_data}"
                    ),
                }
            }
        }

        match expected {
            Some(address) => {
                assert!(
                    !addresses.contains(&address),
                    "case {id:?}: each entry must report an address of its own, got \
                     {address:?} twice"
                );
                addresses.push(address);
            }
            None => without_an_asset += 1,
        }
    }

    assert!(
        addresses.len() > 1,
        "the rows must cover more than one entry with a published asset for the per-entry \
         rule to be observable, got {}",
        addresses.len()
    );
    assert!(
        without_an_asset > 0,
        "the rows must cover at least one entry the catalogue records no asset for, got \
         {without_an_asset}"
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

/// RULE 1 + RULE 3 over the PUBLISHED HEAD of the catalog: the enumeration reports those
/// entries first, in the published order, each under its published icon address or with none
/// at all, and the describe of the same ARN reports the identical display data.
///
/// The rows are [`PUBLISHED_HEAD`] — entries of both id forms, with and without a published
/// asset id, including entries no recorded case of this fix cites (`catalog/Statuspage`,
/// `glue`, `catalog/AdobeConnect`, `catalog/CMNTY`) — plus the custom provider, which the
/// head does not hold and whose published asset the catalog records.
#[tokio::test]
async fn the_published_head_of_the_catalog_is_served_in_its_published_order() {
    let router = router();
    let listed = list_page(&router, Some(PUBLISHED_HEAD.len() as i64)).await;
    assert_eq!(
        listed.len(),
        PUBLISHED_HEAD.len(),
        "a page of {} must report that many entries, got {}",
        PUBLISHED_HEAD.len(),
        listed.len()
    );

    for (index, (id, asset_id)) in PUBLISHED_HEAD.iter().enumerate() {
        let case = format!("position {index} ({id})");
        let arn = provider_arn(id);
        assert_eq!(
            listed[index]["ApplicationProviderArn"].as_str(),
            Some(arn.as_str()),
            "case {case:?}: expected the published entry {arn}, got {}",
            listed[index]
        );
        let expected = asset_id.map(published_icon_url);
        for (read, display_data) in [
            ("listed", &listed[index]["DisplayData"]),
            ("described", &describe(&router, &arn).await.1["DisplayData"]),
        ] {
            match expected.as_deref() {
                Some(address) => assert_eq!(
                    display_data["IconUrl"].as_str(),
                    Some(address),
                    "case {case:?} {read}: expected the published IconUrl {address:?}, got \
                     {display_data}"
                ),
                None => assert_eq!(
                    display_data["IconUrl"],
                    Value::Null,
                    "case {case:?} {read}: the published catalog names no icon asset for this \
                     entry, so no IconUrl may be reported, got {display_data}"
                ),
            }
        }
    }

    // The custom provider is published with an icon too, and it is not in the head: the rule
    // is the record's, not the position's.
    let arn = provider_arn("custom");
    let (status, described) = describe(&router, &arn).await;
    assert_eq!(status, 200, "custom: expected 200, got {status} {described}");
    let custom_asset = state::built_in_application_provider(&arn)
        .expect("the catalog must hold the custom provider")
        .published_icon_asset_id
        .expect("the catalog records the custom provider's published asset");
    assert_eq!(
        described["DisplayData"]["IconUrl"].as_str(),
        Some(published_icon_url(custom_asset).as_str()),
        "custom: expected its published icon address, got {described}"
    );
    assert_eq!(
        described["ApplicationProvider"]["DisplayData"]["IconUrl"],
        described["DisplayData"]["IconUrl"],
        "custom: the whole-provider structure must report the same address, got {described}"
    );
}

/// RULE — an entry's `ResourceServerConfig` reports the access scopes the catalog publishes
/// for it, each under the consent text the published catalog carries for that scope, on both
/// reads.
///
/// The rows are [`PUBLISHED_SCOPES`]: the Athena WorkGroup scope, whose published text is its
/// own, and the Glue propagation scope — an entry this fix's recorded cases do not cite —
/// whose text is the trusted identity propagation sentence.
#[tokio::test]
async fn a_published_access_scope_is_reported_with_its_published_consent_text() {
    let router = router();
    let listed = list_page(&router, Some(PUBLISHED_HEAD.len() as i64)).await;

    for (id, scope_name, detailed_title, long_description) in PUBLISHED_SCOPES {
        let arn = provider_arn(id);
        let entry = listed
            .iter()
            .find(|entry| entry["ApplicationProviderArn"].as_str() == Some(arn.as_str()))
            .unwrap_or_else(|| panic!("case {id:?}: the head of the catalog must list {arn}"));
        let (status, described) = describe(&router, &arn).await;
        assert_eq!(
            status, 200,
            "case {id:?}: DescribeApplicationProvider expected 200, got {status} {described}"
        );

        let case = format!("{id} {scope_name}");
        for (read, config) in [
            ("listed", &entry["ResourceServerConfig"]),
            ("described", &described["ResourceServerConfig"]),
        ] {
            let details = &config["Scopes"][scope_name];
            for (member, expected) in [
                ("DetailedTitle", detailed_title),
                ("LongDescription", long_description),
            ] {
                assert_eq!(
                    details[member].as_str(),
                    Some(*expected),
                    "case {case:?} {read}: expected the scope's published {member} \
                     {expected:?}, got {config}"
                );
                assert!(
                    (1..=128).contains(&expected.chars().count()),
                    "case {case:?}: {member} is 1..128 characters, got {expected:?}"
                );
            }
        }
    }
}
