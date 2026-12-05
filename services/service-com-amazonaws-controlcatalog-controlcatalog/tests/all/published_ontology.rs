// SPDX-License-Identifier: CC0-1.0

//! The Control Catalog serves the ontology it PUBLISHES, not a sample of it.
//!
//! `ListCommonControls` is documented as returning "a paginated list of common controls
//! from the Amazon Web Services Control Catalog", with a filter that "narrows the
//! results to a specific objective" and no filter returning "all common controls"
//! (`smithy_query(query="doc", shape="com.amazonaws.controlcatalog#ListCommonControls")`).
//! So the rule under test here is a COVERAGE rule rather than a per-entry one: every
//! domain the catalog publishes carries objectives, every one of those objectives
//! carries the common controls published under it, and a client that walks domain ->
//! objective -> common control reaches them wherever in the ontology it starts.
//!
//! The last two tests carry the MEMBERSHIP half of the same rule, over the domain level:
//! a recorded `ListDomains` page is the whole published domain set (it carries no
//! `NextToken`), so the page a client reads is exactly the domains the library publishes,
//! each under the identifier the library names it by — never one this project derived,
//! which would resolve to nothing for the client that harvested it and would strand the
//! objectives filtered by it. What the published set contains is therefore also what
//! fixes an objective's parentage: an objective belongs to the published domain whose
//! published paragraph covers its subject, and reports that domain's published ARN and
//! name wherever the catalog describes it.
//!
//! Each test is a TABLE: either the hand-written rows below, which span the published
//! domains, or rows generated from the catalog the service itself serves.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use serde_json::Value;

use crate::control_catalog::{at_path, by_arn, catalog_kind_arn, drain, Emulator};
use crate::published_catalog_identity::{PublishedEntry, DOMAIN, PUBLISHED_ENTRIES};

/// Rows of the ontology the Control Catalog publishes — `domain -> objective ->
/// common control` — one per published domain.
///
/// Source: the common-control library Amazon Web Services publishes for the Control
/// Catalog, as this emulator serves it in
/// `src/state/published_ontology.rs` (that module records the provenance of the table
/// and of the ARN identifiers). The rows deliberately reach into the corners of the
/// ontology rather than its first entries: the legal domain's privacy obligations, the
/// supplier objectives of the risk-management domain and the training objective of the
/// security-strategy domain are exactly the slices a sampled catalog leaves empty.
///
/// `(domain name, objective name, common control name)`.
const PUBLISHED_ROWS: [(&str, &str, &str); 14] = [
    (
        "Asset management",
        "Asset handling",
        "Removable media handling",
    ),
    (
        "Business continuity and recovery",
        "Disaster recovery",
        "Fault tolerance and redundancy",
    ),
    (
        "Data protection",
        "Data loss prevention",
        "Sensitive data discovery",
    ),
    (
        "Data protection",
        "Data backup and recovery",
        "Offsite backup storage",
    ),
    (
        "Identity and access management",
        "Authentication",
        "Session timeout enforcement",
    ),
    (
        "Log monitoring and accountability",
        "Monitoring and alerting",
        "Clock synchronization",
    ),
    (
        "Network security",
        "Network traffic control",
        "Outbound traffic restriction",
    ),
    (
        "Physical security",
        "Environmental protection",
        "Fire detection and suppression",
    ),
    (
        "Secure development lifecycle and change management",
        "Endpoint protection",
        "Application allowlisting",
    ),
    (
        "Secure development lifecycle and change management",
        "Release management",
        "Artifact integrity verification",
    ),
    (
        "Incident management",
        "Incident handling",
        "Breach notification",
    ),
    (
        "Risk management and security assessments",
        "Supplier monitoring",
        "Supplier access termination",
    ),
    (
        "Security strategy, governance, and compliance",
        "Security awareness and training",
        "Phishing simulation",
    ),
    ("Legal", "Data subject rights", "Data subject request handling"),
];

/// The maximum page size `ListCommonControls` admits: the top of the modeled
/// `MaxListCommonControlsResults` range (1..100).
const MAX_LIST_COMMON_CONTROLS_RESULTS: u32 = 100;

/// The `Name` of every item in `items`.
fn names(items: &[Value]) -> BTreeSet<&str> {
    items
        .iter()
        .filter_map(|item| at_path(item, &["Name"]))
        .collect()
}

/// Find the item with this `Name`, or panic naming the case.
fn with_name<'a>(items: &'a [Value], name: &str, case: &str) -> &'a Value {
    items
        .iter()
        .find(|item| item["Name"].as_str() == Some(name))
        .unwrap_or_else(|| {
            panic!(
                "case {case}: expected an entry named {name:?}, got {:?}",
                names(items)
            )
        })
}

/// A member of an item, as a string, or a panic naming the case.
fn member<'a>(item: &'a Value, path: &[&str], case: &str) -> &'a str {
    at_path(item, path).unwrap_or_else(|| {
        panic!("case {case}: {path:?} is missing or not a string in {item:?}")
    })
}

/// Every row of the published ontology is reachable by the walk a client makes:
/// `ListDomains` -> `ListObjectives` filtered to that domain -> `ListCommonControls`
/// filtered to that objective.
#[tokio::test]
async fn every_published_domain_serves_its_objectives_and_their_common_controls() {
    let emulator = Emulator::new();
    let domains = drain(&emulator, "/domains", "Domains", None, "{}").await;

    for (domain_name, objective_name, common_control_name) in PUBLISHED_ROWS {
        let case = format!("{domain_name} / {objective_name} / {common_control_name}");

        let domain = with_name(&domains, domain_name, &case);
        let domain_arn = member(domain, &["Arn"], &case);

        // Page size 1, so the filter and the pagination cursor are exercised together.
        let objectives = drain(
            &emulator,
            "/objectives",
            "Objectives",
            Some(1),
            &format!(r#"{{"ObjectiveFilter":{{"Domains":[{{"Arn":"{domain_arn}"}}]}}}}"#),
        )
        .await;
        let objective = with_name(&objectives, objective_name, &case);
        let objective_arn = member(objective, &["Arn"], &case);

        let common_controls = drain(
            &emulator,
            "/common-controls",
            "CommonControls",
            Some(2),
            &format!(r#"{{"CommonControlFilter":{{"Objectives":[{{"Arn":"{objective_arn}"}}]}}}}"#),
        )
        .await;
        let common_control = with_name(&common_controls, common_control_name, &case);

        // Every member `CommonControlSummary` declares, resolved out of the same
        // catalog ListDomains and ListObjectives report.
        assert_eq!(
            member(common_control, &["Objective", "Arn"], &case),
            objective_arn,
            "case {case}: the common control must report the objective it was filtered by"
        );
        assert_eq!(
            member(common_control, &["Objective", "Name"], &case),
            objective_name,
            "case {case}: the common control must report the objective's published name"
        );
        assert_eq!(
            member(common_control, &["Domain", "Arn"], &case),
            domain_arn,
            "case {case}: the common control must report its objective's domain"
        );
        assert_eq!(
            member(common_control, &["Domain", "Name"], &case),
            domain_name,
            "case {case}: the common control must report the domain's published name"
        );
        let arn = member(common_control, &["Arn"], &case);
        assert!(
            arn.starts_with("arn:aws:controlcatalog:::common-control/"),
            "case {case}: expected a common-control ARN, got {arn:?}"
        );
        assert!(
            !member(common_control, &["Description"], &case).is_empty(),
            "case {case}: a published common control carries a description"
        );
        let create_time = common_control["CreateTime"].as_f64().unwrap_or_else(|| {
            panic!("case {case}: CreateTime is missing from {common_control:?}")
        });
        let last_update_time = common_control["LastUpdateTime"]
            .as_f64()
            .unwrap_or_else(|| {
                panic!("case {case}: LastUpdateTime is missing from {common_control:?}")
            });
        assert!(
            last_update_time >= create_time,
            "case {case}: LastUpdateTime {last_update_time} precedes CreateTime {create_time}"
        );
    }
}

/// No published domain or objective is an empty slice of the catalog: every domain has
/// objectives, every objective has common controls, and the per-objective filters
/// partition the whole common-control population.
///
/// The rows here are generated from the catalog the service serves, so the rule is
/// checked over every entry rather than the fourteen named above.
#[tokio::test]
async fn no_published_domain_or_objective_answers_with_an_empty_slice() {
    let emulator = Emulator::new();
    let domains = drain(&emulator, "/domains", "Domains", None, "{}").await;
    let all_objectives = drain(&emulator, "/objectives", "Objectives", None, "{}").await;
    let all_common_controls =
        drain(&emulator, "/common-controls", "CommonControls", None, "{}").await;

    // Uniqueness over each collection's names and ARNs: a slug duplicated in the
    // published table would collide in the ARN that keys the catalog and drop an entry,
    // which shows up here as a count that does not match.
    for (collection, items) in [
        ("domains", &domains),
        ("objectives", &all_objectives),
        ("common controls", &all_common_controls),
    ] {
        assert_eq!(
            names(items).len(),
            items.len(),
            "case {collection}: {} entries carry only {} distinct names",
            items.len(),
            names(items).len()
        );
        let arns: BTreeSet<&str> = items
            .iter()
            .filter_map(|item| at_path(item, &["Arn"]))
            .collect();
        assert_eq!(
            arns.len(),
            items.len(),
            "case {collection}: {} entries carry only {} distinct ARNs",
            items.len(),
            arns.len()
        );
    }

    let mut objectives_seen = 0usize;
    let mut union: Vec<Value> = Vec::new();
    // How many common controls each objective carries: the ontology publishes a
    // different number under each, so this also pins that the filter counts per
    // objective rather than answering with a fixed slice.
    let mut per_objective: BTreeMap<String, usize> = BTreeMap::new();

    for domain in &domains {
        let domain_name = member(domain, &["Name"], "a domain summary");
        let domain_arn = member(domain, &["Arn"], domain_name);
        let objectives = drain(
            &emulator,
            "/objectives",
            "Objectives",
            None,
            &format!(r#"{{"ObjectiveFilter":{{"Domains":[{{"Arn":"{domain_arn}"}}]}}}}"#),
        )
        .await;
        assert!(
            !objectives.is_empty(),
            "case domain {domain_name}: a published domain carries objectives"
        );
        objectives_seen += objectives.len();

        for objective in &objectives {
            let objective_name = member(objective, &["Name"], domain_name);
            let objective_arn = member(objective, &["Arn"], objective_name);
            let common_controls = drain(
                &emulator,
                "/common-controls",
                "CommonControls",
                None,
                &format!(
                    r#"{{"CommonControlFilter":{{"Objectives":[{{"Arn":"{objective_arn}"}}]}}}}"#
                ),
            )
            .await;
            assert!(
                !common_controls.is_empty(),
                "case objective {objective_name} (domain {domain_name}): a published \
                 objective carries the common controls that meet it"
            );
            for common_control in &common_controls {
                let case = format!("{objective_name} / {}", common_control["Arn"]);
                // The members `CommonControlSummary` declares, over every entry.
                for path in [
                    vec!["Arn"],
                    vec!["Name"],
                    vec!["Description"],
                    vec!["Domain", "Arn"],
                    vec!["Domain", "Name"],
                    vec!["Objective", "Arn"],
                    vec!["Objective", "Name"],
                ] {
                    assert!(
                        !member(common_control, &path, &case).is_empty(),
                        "case {case}: {path:?} came back empty"
                    );
                }
                assert_eq!(
                    member(common_control, &["Objective", "Arn"], &case),
                    objective_arn,
                    "case {case}: the filter returned a common control of another objective"
                );
                assert_eq!(
                    member(common_control, &["Domain", "Arn"], &case),
                    domain_arn,
                    "case {case}: the common control reports a domain that is not its \
                     objective's"
                );
            }
            per_objective.insert(objective_arn.to_string(), common_controls.len());
            union.extend(common_controls);
        }
    }

    assert_eq!(
        objectives_seen,
        all_objectives.len(),
        "the per-domain filters must partition every objective the catalog publishes"
    );
    assert_eq!(
        by_arn(union),
        by_arn(all_common_controls.clone()),
        "the per-objective filters must partition every common control the catalog \
         publishes"
    );
    let distinct_sizes: BTreeSet<usize> = per_objective.values().copied().collect();
    assert!(
        distinct_sizes.len() > 1,
        "the published objectives carry different numbers of common controls, so the \
         filtered counts must differ: {per_objective:?}"
    );
}

/// The published common-control population is larger than one maximum-sized page, so a
/// paginated walk does not terminate on its first page — and walking it with the
/// maximum page size visits every entry exactly once, in the same order as the
/// smallest.
#[tokio::test]
async fn the_common_control_population_outgrows_one_maximum_sized_page() {
    let emulator = Emulator::new();

    let first_page = emulator
        .ok(
            &format!("/common-controls?maxResults={MAX_LIST_COMMON_CONTROLS_RESULTS}"),
            "{}",
        )
        .await;
    let returned = first_page["CommonControls"]
        .as_array()
        .map(Vec::len)
        .unwrap_or_default();
    assert_eq!(
        returned, MAX_LIST_COMMON_CONTROLS_RESULTS as usize,
        "case maxResults={MAX_LIST_COMMON_CONTROLS_RESULTS}: the published catalog fills a \
         maximum-sized page, got {returned} entries"
    );
    assert!(
        first_page
            .get("NextToken")
            .and_then(Value::as_str)
            .is_some(),
        "case maxResults={MAX_LIST_COMMON_CONTROLS_RESULTS}: entries remain after a full \
         page, so a usable NextToken must come back: {first_page:?}"
    );

    // Each page size spans the whole population, in one order.
    let whole = drain(&emulator, "/common-controls", "CommonControls", None, "{}").await;
    for page_size in [1u32, 7, MAX_LIST_COMMON_CONTROLS_RESULTS] {
        let paged = drain(
            &emulator,
            "/common-controls",
            "CommonControls",
            Some(page_size),
            "{}",
        )
        .await;
        assert_eq!(
            paged, whole,
            "case maxResults={page_size}: a paginated walk must yield the same common \
             controls, in the same order, as the default page size"
        );
    }
    assert!(
        whole.len() > MAX_LIST_COMMON_CONTROLS_RESULTS as usize,
        "the published catalog holds more common controls than one page: {} entries",
        whole.len()
    );
}

/// The domain rows of the published-identity table: the domains the library publishes,
/// each with the identifier its published ARN carries.
fn published_domains() -> Vec<&'static PublishedEntry> {
    PUBLISHED_ENTRIES
        .iter()
        .filter(|row| row.kind == DOMAIN)
        .collect()
}

/// The published name of the domain `identifier` names, as the published-identity table
/// records it.
fn published_domain_name(identifier: &str) -> &'static str {
    published_domains()
        .into_iter()
        .find(|row| row.identifier == identifier)
        .unwrap_or_else(|| panic!("case domain {identifier}: no published domain is recorded"))
        .name
}

/// `ListDomains` serves EXACTLY the domains the library publishes, each under the
/// identifier the library names it by.
///
/// The recorded `ListDomains` page carries the whole published domain set — it comes back
/// without a `NextToken` — so the published domain ARNs are known in full, and the page a
/// client reads may neither drop one of them nor add a domain of this project's own: the
/// ARN of such a domain resolves to nothing on the service the client joins against, and
/// the objectives and common controls under it are reachable only through that dead ARN.
/// The rows are every domain the published-identity table records, and they are compared
/// as a SET against the whole served page, so a surplus domain fails the test as surely as
/// a missing one. Walked at the listing's own page size and one domain per page, because
/// `MaxResults` pages the publication rather than selecting what is published.
#[tokio::test]
async fn listdomains_serves_exactly_the_published_domain_set() {
    let emulator = Emulator::new();
    let published: BTreeSet<String> = published_domains()
        .into_iter()
        .map(|row| catalog_kind_arn(DOMAIN, row.identifier))
        .collect();
    assert!(
        published.len() > 10,
        "case table: the published domain rows must span the library, got {}",
        published.len()
    );

    for page_size in [None, Some(1u32)] {
        let served = drain(&emulator, "/domains", "Domains", page_size, "{}").await;
        let served_arns: BTreeSet<String> = served
            .iter()
            .filter_map(|domain| at_path(domain, &["Arn"]).map(str::to_string))
            .collect();
        assert_eq!(
            served_arns, published,
            "case maxResults={page_size:?}: expected exactly the published domain ARNs \
             {published:?}, got {served_arns:?}"
        );
        for row in published_domains() {
            let arn = catalog_kind_arn(DOMAIN, row.identifier);
            let case = format!("domain {} maxResults={page_size:?}", row.identifier);
            let domain = served
                .iter()
                .find(|domain| at_path(domain, &["Arn"]) == Some(arn.as_str()))
                .unwrap_or_else(|| panic!("case {case}: the page must carry {arn}"));
            assert_eq!(
                at_path(domain, &["Name"]),
                Some(row.name),
                "case {case}: expected the published name {:?}, got {:?}",
                row.name,
                domain["Name"]
            );
        }
    }
}

/// One objective and the domain whose published paragraph covers its subject:
/// `(objective name, the published identifier of that domain)`.
///
/// Source: the paragraph each domain is published with, as the published-identity table
/// records it — configuration management and the systems it is applied to under the secure
/// development lifecycle domain, vulnerability management and the assessments and
/// monitoring that find it (including of a supplier) under the risk-management domain,
/// security governance policies and the people screened for and trained on them under the
/// security-strategy domain, the obligations the law imposes under the legal domain, and
/// the data a backup holds or encryption protects under the data protection domain. The
/// rows span five published domains and both the objectives whose published identifier is
/// recorded and those served under a minted one.
const DOMAIN_SCOPE_ROWS: &[(&str, &str)] = &[
    ("Configuration baselines", "eyrstdrz8kmo28x5j8vgal6au"),
    ("Endpoint protection", "eyrstdrz8kmo28x5j8vgal6au"),
    ("Change management", "eyrstdrz8kmo28x5j8vgal6au"),
    (
        "Patch and vulnerability management",
        "70qzkmyi2s3oxheokg6jqqiy7",
    ),
    ("Supplier risk assessment", "70qzkmyi2s3oxheokg6jqqiy7"),
    ("Supplier monitoring", "70qzkmyi2s3oxheokg6jqqiy7"),
    ("Policy management", "bqimrxnye01kph8z4lvy0ndp8"),
    ("Personnel security", "bqimrxnye01kph8z4lvy0ndp8"),
    (
        "Security awareness and training",
        "bqimrxnye01kph8z4lvy0ndp8",
    ),
    ("Privacy notice and consent", "1yz9ep0ymkt1vufn0y3kyyhzv"),
    ("Data subject rights", "1yz9ep0ymkt1vufn0y3kyyhzv"),
    ("Compliance management", "1yz9ep0ymkt1vufn0y3kyyhzv"),
    ("Data backup and recovery", "884eyhr622uy73h6i1mjb9lfb"),
    (
        "Encryption of data in transit and at rest",
        "884eyhr622uy73h6i1mjb9lfb",
    ),
];

/// Every objective belongs to a PUBLISHED domain, and reports that domain's published ARN
/// and name — in the unfiltered page, in the page the domain's own filter narrows to, and
/// in every common control it carries.
///
/// The domain an objective hangs under is what a client walks the catalog by, so it is a
/// published fact about the objective rather than a grouping this project may choose: each
/// row's objective is checked against the domain whose published paragraph names its
/// subject. Checked over the whole served population too — no objective may report a
/// domain the catalog does not publish — so an objective re-parented onto a domain of this
/// project's own fails here.
#[tokio::test]
async fn every_objective_reports_the_published_domain_whose_scope_covers_it() {
    let emulator = Emulator::new();
    let domains = drain(&emulator, "/domains", "Domains", None, "{}").await;
    let published_arns: BTreeSet<&str> = domains
        .iter()
        .filter_map(|domain| at_path(domain, &["Arn"]))
        .collect();
    let objectives = drain(&emulator, "/objectives", "Objectives", None, "{}").await;

    for objective in &objectives {
        let case = format!("objective {:?}", objective["Arn"]);
        let domain_arn = member(objective, &["Domain", "Arn"], &case);
        assert!(
            published_arns.contains(domain_arn),
            "case {case}: expected a domain ListDomains publishes, got {domain_arn:?}"
        );
    }

    for (objective_name, domain_identifier) in DOMAIN_SCOPE_ROWS {
        let case = format!("objective {objective_name} / domain {domain_identifier}");
        let domain_arn = catalog_kind_arn(DOMAIN, domain_identifier);
        let domain_name = published_domain_name(domain_identifier);
        let objective = with_name(&objectives, objective_name, &case);
        assert_eq!(
            member(objective, &["Domain", "Arn"], &case),
            domain_arn,
            "case {case}: the objective must report the published domain whose scope \
             covers it"
        );
        assert_eq!(
            member(objective, &["Domain", "Name"], &case),
            domain_name,
            "case {case}: the objective must report that domain's published name"
        );

        // The same parentage through the filter a client builds from the domain ARN it
        // harvested, one objective per page as well.
        let body = format!(r#"{{"ObjectiveFilter":{{"Domains":[{{"Arn":"{domain_arn}"}}]}}}}"#);
        for page_size in [None, Some(1u32)] {
            let filtered = drain(&emulator, "/objectives", "Objectives", page_size, &body).await;
            let objective_arn = member(objective, &["Arn"], &case);
            assert!(
                filtered
                    .iter()
                    .any(|item| at_path(item, &["Arn"]) == Some(objective_arn)),
                "case {case} maxResults={page_size:?}: the domain's filtered page must \
                 carry {objective_arn}, got {:?}",
                names(&filtered)
            );
        }

        // ... and in every common control the objective carries, which reports the
        // objective's domain as its own.
        let objective_arn = member(objective, &["Arn"], &case);
        let body = format!(
            r#"{{"CommonControlFilter":{{"Objectives":[{{"Arn":"{objective_arn}"}}]}}}}"#
        );
        let common_controls =
            drain(&emulator, "/common-controls", "CommonControls", None, &body).await;
        assert!(
            !common_controls.is_empty(),
            "case {case}: the objective's common controls must come back"
        );
        for common_control in &common_controls {
            assert_eq!(
                member(common_control, &["Domain", "Arn"], &case),
                domain_arn,
                "case {case}: a common control must report its objective's published \
                 domain, got {common_control:?}"
            );
        }
    }
}
