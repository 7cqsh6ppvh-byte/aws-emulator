// SPDX-License-Identifier: CC0-1.0

//! WHICH objectives a published Control Catalog domain publishes, read through the domain
//! ARN a client harvests from `ListDomains`.
//!
//! The rule under test: **the catalog's taxonomy is Amazon Web Services-owned read-only
//! published content, so an entry is served under the identifier and name the publication
//! holds for it, and an objective is published under the domain the publication puts it
//! in** — `ListDomains` and `ListObjectives` are `@readonly`, take no resource identifier
//! and answer `Domains` / `Objectives` `@required`, `ObjectiveSummary$Domain` is the
//! "domain that the objective belongs to", and `ObjectiveFilter` only "narrows the results
//! to a specific domain" (`smithy_query(query="operation",
//! operation="ListDomains,ListObjectives", model_path="services/\
//! service-com-amazonaws-controlcatalog-controlcatalog/smithy-model/\
//! com-amazonaws-controlcatalog-controlcatalog.json")`).
//!
//! The owning crate's `tests/all/published_catalog_identity.rs` pins each entry's published
//! ARN, name and paragraph, and that an objective names its domain, and its
//! `tests/all/control_catalog.rs` pins that the per-domain filters add up to the unfiltered
//! listing; the MEMBERSHIP in the other direction is what this suite pins — the set of
//! catalogued objectives a published domain ARN answers with, and that no objective comes
//! back under two domains. The rows span what the rule generalises over: domains publishing
//! five, three and one catalogued objective and domains whose catalogued objective set this
//! project does not hold, and every assertion is made at each page size the listing is
//! walked with.
//!
//! This suite lives here, beside the other suites of the assembled emulator, because the
//! owning crate declares its suites in a hand-written `tests/all.rs`, which a fix may not
//! edit; the router's `tests/all/` picks a new suite up with nothing to declare. The
//! session, the ARN form and the paginated walk come from the sibling
//! `controlcatalog_published_asset_library` suite rather than a second copy of them.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::controlcatalog_published_asset_library::{
    catalog_arn, emulator, listed_by_arn, PAGE_SIZES,
};

/// One published domain and the objectives the publication puts under it.
///
/// Source: the Control Catalog's own published taxonomy, as a recorded `ListDomains` /
/// `ListObjectives` response carries it — the opaque identifier an entry's ARN holds and
/// the name it is published under. `objectives` is empty for a domain whose catalogued
/// objective set this project does not hold; such a domain still has to publish objectives,
/// which the test below requires separately.
struct PublishedDomain {
    identifier: &'static str,
    name: &'static str,
    objectives: &'static [(&'static str, &'static str)],
}

/// The published domains this project holds the identity of, and their catalogued
/// objectives.
const PUBLISHED_DOMAINS: &[PublishedDomain] = &[
    PublishedDomain {
        identifier: "d4msesd9vvmzmmuvlv06m92uq",
        name: "Asset management",
        objectives: &[
            ("ad11p1961s8erra9m185wa1nn", "Asset inventory management"),
            ("90gifwthorhxhxq7m0rtss98u", "Asset classification"),
            ("3frxxgl64u9kzttiuheywykf7", "Asset maintenance"),
            ("5ve4jodybrg8wnky75fp50sbf", "Asset lifecycle management"),
            (
                "ags5wgkyvwriix77zegtwhyo9",
                "Asset loss prevention, response, and recovery",
            ),
        ],
    },
    PublishedDomain {
        identifier: "33mjpzadrlwo1by3c1012ai5i",
        name: "Business continuity and recovery",
        objectives: &[
            ("9l3arklghxiyc6ehiknf70gti", "Business continuity"),
            ("8fub2rjbldjmrseky5zqny6b0", "Disaster recovery"),
            (
                "3s5p8yvz8hb972himz4wdvag5",
                "Crisis and emergency management",
            ),
        ],
    },
    PublishedDomain {
        identifier: "eyrstdrz8kmo28x5j8vgal6au",
        name: "Secure development lifecycle and change management",
        objectives: &[("14qj3s9axkdma059lhktc14dx", "Change management")],
    },
    PublishedDomain {
        identifier: "884eyhr622uy73h6i1mjb9lfb",
        name: "Data protection",
        objectives: &[(
            "ckq1iu6726fp2eyp3zhbctae4",
            "Data classification and handling",
        )],
    },
    PublishedDomain {
        identifier: "avh1ncrx6oyndrbsv0rfywvat",
        name: "Identity and access management",
        objectives: &[],
    },
    PublishedDomain {
        identifier: "acslzu9jr992jv4hjejegjnf0",
        name: "Incident management",
        objectives: &[],
    },
    PublishedDomain {
        identifier: "1yz9ep0ymkt1vufn0y3kyyhzv",
        name: "Legal",
        objectives: &[],
    },
    PublishedDomain {
        identifier: "2oc9yao2szxsquya737481hw9",
        name: "Network security",
        objectives: &[],
    },
    PublishedDomain {
        identifier: "70qzkmyi2s3oxheokg6jqqiy7",
        name: "Risk management and security assessments",
        objectives: &[],
    },
    PublishedDomain {
        identifier: "996b3qixyfm57kat9vwwu8hy1",
        name: "Log monitoring and accountability",
        objectives: &[],
    },
    PublishedDomain {
        identifier: "bn9ck1b74fp4b4wdysq0fanpc",
        name: "Physical security",
        objectives: &[],
    },
];

/// A member of a served entry, as a string, or a panic naming the case.
fn member<'a>(entry: &'a Value, path: &[&str], case: &str) -> &'a str {
    let mut cursor = entry;
    for step in path {
        cursor = &cursor[*step];
    }
    cursor
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: {path:?} is missing or not a string in {entry:?}"))
}

/// The body that narrows `ListObjectives` to one domain ARN.
fn domain_filter(domain_arn: &str) -> String {
    format!(r#"{{"ObjectiveFilter":{{"Domains":[{{"Arn":"{domain_arn}"}}]}}}}"#)
}

/// Every published domain answers with the catalogued objectives published under it, each
/// under its published ARN and name and naming that domain, at every page size.
#[tokio::test]
async fn every_published_domain_publishes_its_catalogued_objectives() {
    let router = emulator();

    for page_size in PAGE_SIZES {
        let case = format!("library maxResults={page_size:?}");
        let domains = listed_by_arn(&router, "/domains", "Domains", page_size, "{}", &case).await;
        assert!(
            !domains.is_empty(),
            "case {case}: ListDomains must serve the published domains"
        );
        let whole =
            listed_by_arn(&router, "/objectives", "Objectives", page_size, "{}", &case).await;

        for row in PUBLISHED_DOMAINS {
            let domain_arn = catalog_arn("domain", row.identifier);
            let case = format!("domain {} maxResults={page_size:?}", row.identifier);
            let domain = domains.get(&domain_arn).unwrap_or_else(|| {
                panic!(
                    "case {case}: expected the published domain {domain_arn}, got {:?}",
                    domains.keys()
                )
            });
            assert_eq!(
                member(domain, &["Name"], &case),
                row.name,
                "case {case}: expected the published name {:?}, got {:?}",
                row.name,
                domain["Name"]
            );

            let filtered = listed_by_arn(
                &router,
                "/objectives",
                "Objectives",
                page_size,
                &domain_filter(&domain_arn),
                &case,
            )
            .await;
            assert!(
                !filtered.is_empty(),
                "case {case}: a published domain publishes objectives, and they must come \
                 back for the domain ARN a client harvested"
            );

            // Nothing the filter answers belongs to another domain, and nothing it answers
            // is absent from the unfiltered publication.
            for (arn, objective) in &filtered {
                let entry_case = format!("objective {arn} under {case}");
                assert_eq!(
                    member(objective, &["Domain", "Arn"], &entry_case),
                    domain_arn,
                    "case {entry_case}: a filtered objective must name the domain filtered \
                     on, got {:?}",
                    objective["Domain"]
                );
                assert_eq!(
                    member(objective, &["Domain", "Name"], &entry_case),
                    row.name,
                    "case {entry_case}: expected the domain's published name {:?}, got {:?}",
                    row.name,
                    objective["Domain"]
                );
                assert_eq!(
                    whole.get(arn),
                    Some(objective),
                    "case {entry_case}: the unfiltered listing must publish the same record \
                     the filter answers"
                );
            }

            for (identifier, name) in row.objectives {
                let arn = catalog_arn("objective", identifier);
                let entry_case = format!("objective {identifier} maxResults={page_size:?}");
                let objective = filtered.get(&arn).unwrap_or_else(|| {
                    panic!(
                        "case {entry_case}: expected the catalogued objective {arn} under \
                         {domain_arn}, got {:?}",
                        filtered.keys()
                    )
                });
                assert_eq!(
                    member(objective, &["Name"], &entry_case),
                    *name,
                    "case {entry_case}: expected the published name {name:?}, got {:?}",
                    objective["Name"]
                );
            }
        }
    }
}

/// A published objective belongs to ONE domain: no domain's filter answers with an
/// objective another domain's filter answered with.
///
/// That the per-domain filters add up to the unfiltered listing is the owning crate's
/// `tests/all/control_catalog.rs`; what is added here is the exclusivity, which a
/// publication that put one objective under two domains would break while still totalling
/// correctly.
#[tokio::test]
async fn no_published_objective_comes_back_under_two_domains() {
    let router = emulator();
    let case = "the published objective population";

    let domains = listed_by_arn(&router, "/domains", "Domains", None, "{}", case).await;

    let mut owner: BTreeMap<String, String> = BTreeMap::new();
    for domain_arn in domains.keys() {
        let filtered = listed_by_arn(
            &router,
            "/objectives",
            "Objectives",
            None,
            &domain_filter(domain_arn),
            case,
        )
        .await;
        for arn in filtered.into_keys() {
            if let Some(first) = owner.get(&arn) {
                panic!(
                    "case {case}: objective {arn} came back under both {first} and \
                     {domain_arn}, but a published objective belongs to one domain"
                );
            }
            owner.insert(arn, domain_arn.clone());
        }
    }
    assert!(
        !owner.is_empty(),
        "case {case}: the published domains must answer with objectives"
    );
}
