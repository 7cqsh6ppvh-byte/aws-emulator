// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for WHICH document the service-owned workload catalogue publishes for
//! each of its entries, driven over HTTP through the same router the production emulator
//! serves with.
//!
//! RULE: the document a catalogue entry reports is the address published WITH that entry —
//! stored on the entry's record and reported verbatim by every view of it — never an
//! address built from the entry's name or from the page name another entry is documented
//! at. The publishers' addresses follow no one template (one application entry of the
//! Launch Wizard user guide is documented at `launch-wizard-sap.html`, another at
//! `launch-wizard-active-directory-landing.html`, a solution at the `solution-overview`
//! page of its own implementation guide), so a document derived from an entry's name
//! addresses a page the publisher does not serve.
//!
//! The SHAPE of these members — present, absolute, one per entry, stable across reads, and
//! absent on a deployment pattern version, which publishes no document of its own — is
//! `tests/all/catalogue_published_urls.rs`; this suite is about WHICH address each entry
//! carries, over the whole published catalogue rather than the one entry a report cites:
//! the rows differ in who publishes the entry (Launch Wizard itself and the AWS Solutions
//! Library), in which guide documents it, and in the form of the address inside that guide.

use serde_json::json;

use crate::catalogue_published_metadata::PUBLISHED_CATALOGUE;
use crate::harness::Harness;

/// The routes the model binds the two workload views to.
const WORKLOAD_PATH: &str = "/getWorkload";
/// See [`WORKLOAD_PATH`].
const WORKLOADS_PATH: &str = "/listWorkloads";

/// The host the documents of this catalogue are published on.
const DOCUMENTATION_HOST: &str = "https://docs.aws.amazon.com/";

/// The guide Launch Wizard documents the applications it deploys itself in.
const USER_GUIDE: &str = "https://docs.aws.amazon.com/launchwizard/latest/userguide/";

/// The guide an AWS Solutions Library solution is documented in.
const SOLUTIONS_GUIDE: &str = "https://docs.aws.amazon.com/solutions/latest/";

/// The `documentationUrl` of the record `GetWorkload` reports for `name`.
async fn document_of_entry(harness: &Harness, name: &str) -> String {
    let body = harness
        .ok(name, WORKLOAD_PATH, json!({"workloadName": name}))
        .await;
    body["workload"]["documentationUrl"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {name:?}: GetWorkload must report a documentationUrl, got {body}")
        })
        .to_string()
}

/// The `documentationUrl` each entry of the catalogue listing reports, keyed by
/// `workloadName`.
async fn documents_of_listing(harness: &Harness) -> Vec<(String, String)> {
    let body = harness.ok("listWorkloads", WORKLOADS_PATH, json!({})).await;
    body["workloads"]
        .as_array()
        .unwrap_or_else(|| panic!("ListWorkloads must report a workloads list, got {body}"))
        .iter()
        .map(|summary| {
            let name = summary["workloadName"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let document = summary["documentationUrl"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!(
                        "case {name:?}: the listing must report a documentationUrl, got {summary}"
                    )
                })
                .to_string();
            (name, document)
        })
        .collect()
}

#[tokio::test]
async fn every_entry_publishes_the_address_its_publisher_publishes_rather_than_a_name_template() {
    let harness = Harness::new();
    let listed: Vec<(String, String)> = documents_of_listing(&harness).await;

    // One row per published entry — the applications Launch Wizard deploys itself and the
    // solutions it deploys for their owners — so the rule is asserted over the whole
    // catalogue and not only for the entry a report cited.
    assert!(
        PUBLISHED_CATALOGUE.len() >= 2,
        "the published catalogue must hold more than one entry for this table to span it, \
         got {}",
        PUBLISHED_CATALOGUE.len()
    );
    for entry in PUBLISHED_CATALOGUE {
        let case = entry.workload;
        let published = entry.documentation_url;

        // The address a publisher serves: absolute, on the documentation host, naming a
        // page of a guide.
        assert!(
            published.starts_with(DOCUMENTATION_HOST)
                && published.ends_with(".html")
                && !published.contains(char::is_whitespace),
            "case {case:?}: a published document must be an absolute page of \
             {DOCUMENTATION_HOST:?}, got {published:?}"
        );

        let reported = document_of_entry(&harness, entry.workload).await;
        assert_eq!(
            reported, published,
            "case {case:?}: expected the document published with the entry {published:?}, \
             got {reported:?}"
        );

        // Both views read the one record, so the listing hands a client the same address
        // the entry's own read does.
        let listing = listed
            .iter()
            .find(|(name, _)| name == entry.workload)
            .map(|(_, document)| document.clone())
            .unwrap_or_else(|| {
                panic!("case {case:?}: the listing must report this published entry, got {listed:?}")
            });
        assert_eq!(
            listing, published,
            "case {case:?}: expected the listing to report {published:?}, got {listing:?}"
        );
    }

    // And no address the catalogue reports is one a client could have COMPUTED from the
    // entry's name: for each page-name template a reader might take the catalogue to
    // follow, at least one entry is documented somewhere else, so an entry's document can
    // only be read off its record.
    for template in [
        |slug: &str| format!("{USER_GUIDE}launch-wizard-{slug}.html"),
        |slug: &str| format!("{USER_GUIDE}launch-wizard-{slug}-landing.html"),
        |slug: &str| format!("{SOLUTIONS_GUIDE}{slug}/solution-overview.html"),
    ] {
        let derived: Vec<(String, String)> = listed
            .iter()
            .map(|(name, document)| (document.clone(), template(&kebab_case(name))))
            .filter(|(document, candidate)| document == candidate)
            .collect();
        assert!(
            derived.len() < listed.len(),
            "no page-name template may reproduce every entry's document, since each is the \
             address published with its entry, got {derived:?}"
        );
    }
}

/// `name` as a page-name slug a reader might expect a document address to be built from:
/// word boundaries of a `WorkloadName` (`^[A-Za-z][a-zA-Z0-9-_]*$`) become hyphens and the
/// letters fold to lower case (`MicrosoftActiveDirectory` -> `microsoft-active-directory`).
fn kebab_case(name: &str) -> String {
    let mut slug = String::with_capacity(name.len() + 4);
    for character in name.chars() {
        if character.is_ascii_uppercase() && !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
        if character == '_' {
            slug.push('-');
        } else {
            slug.extend(character.to_lowercase());
        }
    }
    slug
}
