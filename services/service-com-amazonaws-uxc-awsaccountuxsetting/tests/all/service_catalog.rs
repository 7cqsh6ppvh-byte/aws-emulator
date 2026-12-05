// SPDX-License-Identifier: CC0-1.0

//! What `ListServices` enumerates: the catalog's NAMESPACE, its shape, and that it
//! is big enough for paging to be real.
//!
//! The rule, in one sentence: `ListServices` enumerates the identifiers the real
//! service publishes for the `visibleServices` setting — the ones a console client
//! can discover and then set — so every identifier that published list names is
//! reported here and settable, and an identifier it does not name (a bare SigV4
//! signing name of a service published under another identifier, a service the
//! console files under another service's home) is neither
//! (`smithy_query(query="doc", shape="ListServices")`: the returned identifiers are
//! the ones "you can use as values for the `visibleServices` setting", which
//! "controls only the appearance of services in the Amazon Web Services Management
//! Console").
//!
//! The two namespaces overlap — `s3`, `ec2` and `lambda` are the same string in
//! both, and are the three the model's own `@examples` output lists — so a suite
//! that only asserted "some identifiers are present" could not tell a
//! prefix-derived catalog from the published one. The table below therefore spans
//! services where a published identifier and a withheld prefix differ, each row
//! naming the identifier that must be in the catalog and the prefix that must not.
//!
//! What this suite does NOT assert: AWS's own catalog "var[ies] by Amazon Web
//! Services partition" (the operation doc) and grows with every launch, so its
//! exact membership and size on a given day is environment data rather than a
//! rule. What the rows assert is that a named identifier is discoverable, settable
//! and read back — never a page's length or an entry's index.

use crate::wire::{
    build_router, get_customizations, is_legal_service, list_page, update_customizations,
    whole_catalog,
};
use serde_json::json;

/// The modelled `ServiceList` `@length` max
/// (`smithy_query(query="shape", shape="ServiceList")`): one page can carry no more
/// than this, so the catalog stays inside it to remain reportable in full.
const SERVICE_LIST_MAX_ITEMS: usize = 500;

/// The least a catalog of this namespace may hold and still be a discovery list a
/// console client can work from: AWS publishes service homes in the hundreds, and
/// the operation tells callers to "use pagination to retrieve all results", which
/// is only true of a catalog that outruns the page sizes clients ask for.
const MATERIALLY_COMPLETE: usize = 200;

/// The whole catalog, assembled by WALKING the pages rather than by asking for it
/// unsized: the rows below are about the catalog's membership and order, so they
/// must not also depend on an unsized page being able to carry every entry.
///
/// Bounded by the modelled `ServiceList` max in BOTH dimensions — entries seen and
/// pages requested — so a listing that kept minting tokens (or minted one for an
/// empty page) fails the assertion instead of walking forever.
async fn reported_catalog() -> Vec<String> {
    const PAGE_SIZE: i64 = 50;
    let max_pages = SERVICE_LIST_MAX_ITEMS / PAGE_SIZE as usize + 1;

    let router = build_router();
    let mut entries: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    for page_number in 1..=max_pages {
        let (page, next) = list_page(&router, Some(PAGE_SIZE), token.as_deref()).await;
        entries.extend(page);
        assert!(
            entries.len() <= SERVICE_LIST_MAX_ITEMS,
            "walking the catalog must terminate inside the modelled ServiceList max of \
             {SERVICE_LIST_MAX_ITEMS}, got {} entries by page {page_number}",
            entries.len()
        );
        match next {
            None => return entries,
            Some(next) => token = Some(next),
        }
    }
    panic!(
        "walking the catalog at {PAGE_SIZE} entries a page must end within {max_pages} pages, \
         got {} entries and another token",
        entries.len()
    );
}

/// The namespace rule, over the services whose console identifier and endpoint
/// prefix are DIFFERENT strings: the console identifier is in the catalog, the
/// endpoint prefix is not.
///
/// Rows differ along how the two namespaces diverge: a different spelling of the
/// same service (`cognito` vs `cognito-idp`), a service the console files under
/// another service's home (`logs` and `monitoring` both live under `cloudwatch`,
/// Elastic Load Balancing under `ec2`), a companion signing name of a service that
/// is itself an entry (`emr-containers`, `ds-data`), and a prefix with no console
/// home at all (`sts`, `execute-api`), where the row asserts only the absence.
#[tokio::test]
async fn the_catalog_is_the_console_identifier_namespace_not_the_endpoint_prefix_one() {
    let catalog = reported_catalog().await;

    // (case, the console identifier this service's home is published under,
    //  the SigV4 endpoint prefix that must NOT be reported as an identifier)
    let rows: [(&str, Option<&str>, &str); 9] = [
        ("Amazon Cognito", Some("cognito"), "cognito-idp"),
        ("CloudWatch Logs", Some("cloudwatch"), "logs"),
        ("CloudWatch metrics", Some("cloudwatch"), "monitoring"),
        ("Amazon EMR on EKS", Some("elasticmapreduce"), "emr-containers"),
        ("AWS Directory Service Data", Some("ds"), "ds-data"),
        ("Elastic Load Balancing", Some("ec2"), "elasticloadbalancing"),
        ("Amazon Keyspaces", Some("keyspaces"), "cassandra"),
        // Signing names with no console service home of their own.
        ("AWS STS", None, "sts"),
        ("API Gateway's data plane", None, "execute-api"),
    ];

    for (case, console_identifier, endpoint_prefix) in rows {
        if let Some(identifier) = console_identifier {
            assert!(
                catalog.iter().any(|entry| entry == identifier),
                "case {case:?}: expected the console identifier {identifier:?} in the catalog, \
                 got a catalog of {} entries starting {:?}",
                catalog.len(),
                &catalog[..catalog.len().min(5)]
            );
        }
        assert!(
            !catalog.iter().any(|entry| entry == endpoint_prefix),
            "case {case:?}: expected the endpoint prefix {endpoint_prefix:?} NOT to be reported \
             as a console service identifier, got it at index {:?}",
            catalog.iter().position(|entry| entry == endpoint_prefix)
        );
    }
}

/// The same namespace, spanned by the FORM of an identifier rather than by the
/// contrast with a prefix: every row is a console service home the issue's
/// recording did not cite, and the rows differ along segment count, segment
/// content (letters, letters and digits), and size — the shortest identifier the
/// model's `@length(1, 64)` admits through the longest entry this catalog holds.
#[tokio::test]
async fn identifiers_across_the_namespace_are_reported_whatever_their_form() {
    let catalog = reported_catalog().await;

    // (case, identifier)
    let rows: [(&str, &str); 10] = [
        ("one segment, letters only", "cloudformation"),
        ("one segment at the model's minimum length", "q"),
        ("one segment ending in a digit", "cloud9"),
        ("one segment with digits inside it", "route53"),
        ("two characters, letter then digit", "m2"),
        ("letters then a version digit", "wafv2"),
        ("two hyphen-separated segments", "license-manager"),
        ("two segments, the second a digit-bearing word", "workspaces-web"),
        ("three hyphen-separated segments", "network-security-manager"),
        ("one long unsegmented word", "applicationrecoverycontroller"),
    ];

    for (case, identifier) in rows {
        assert!(
            is_legal_service(identifier),
            "case {case:?}: this row must itself be a value the model admits, got {identifier:?}"
        );
        assert!(
            catalog.iter().any(|entry| entry == identifier),
            "case {case:?}: expected {identifier:?} in the catalog, got {} entries",
            catalog.len()
        );
    }
}

/// Every entry is a value the model admits as a `Service`, and the catalog is one
/// stable, duplicate-free order — the invariant an offset-bearing page token
/// depends on.
#[tokio::test]
async fn catalog_entries_are_legal_service_identifiers_in_one_stable_order() {
    let catalog = reported_catalog().await;

    for entry in &catalog {
        assert!(
            is_legal_service(entry),
            "every entry must satisfy Service @length(1, 64) and \
             @pattern ^[a-z0-9]+(-[a-z0-9]+)*$, got {entry:?}"
        );
    }
    for pair in catalog.windows(2) {
        assert!(
            pair[0] < pair[1],
            "the catalog must be strictly increasing (sorted and duplicate-free), got \
             {:?} before {:?}",
            pair[0],
            pair[1]
        );
    }
}

/// The catalog is big enough for the operation's own advice — "use pagination to
/// retrieve all results" — to mean something: a client sizing pages the way a
/// console does walks several of them, and the whole catalog still fits the
/// modelled `ServiceList` bound.
#[tokio::test]
async fn the_catalog_spans_several_pages_at_the_page_sizes_a_client_asks_for() {
    let router = build_router();
    let catalog = whole_catalog(&router).await;

    assert!(
        (MATERIALLY_COMPLETE..=SERVICE_LIST_MAX_ITEMS).contains(&catalog.len()),
        "expected a catalog of at least {MATERIALLY_COMPLETE} entries and no more than the \
         modelled ServiceList max of {SERVICE_LIST_MAX_ITEMS}, got {}",
        catalog.len()
    );

    for size in [10_i64, 25, 50, 100] {
        let (page, token) = list_page(&router, Some(size), None).await;
        assert_eq!(
            page.len(),
            size as usize,
            "case maxResults={size}: a full first page must carry exactly {size} entries, got {}",
            page.len()
        );
        assert!(
            token.is_some(),
            "case maxResults={size}: a catalog of {} entries must offer a second page",
            catalog.len()
        );
        assert_eq!(
            page,
            catalog[..size as usize].to_vec(),
            "case maxResults={size}: the first page must be the catalog's own first slice, got \
             {page:?}"
        );
    }
}

/// The identifiers the published discovery call names, each one REPORTED by
/// `ListServices`, SETTABLE as a `visibleServices` value and read back by
/// `GetAccountCustomizations` — the three sides of one rule, since `ListServices`
/// returns the identifiers "you can use as values for the `visibleServices`
/// setting" and that member's own doc sends a caller here "for valid service
/// identifiers" (`smithy_query(query="doc", shape="ListServices")`,
/// `smithy_query(query="operation", operation="UpdateAccountCustomizations")`): an
/// identifier the published list names and this catalog omits is a value a client
/// discovers on the real service and cannot set here.
///
/// Rows span the FORM and SIZE of a published identifier — two characters through
/// twenty-eight, one segment through three, a service's API service code
/// (`ds`, `es`, `ssm`, `sso`, `elasticmapreduce`), the word a console home is
/// published under (`quick`, `settings`, `kafka`, `geo`), digit-bearing and
/// hyphen-bearing forms — and include entries the issue that prompted this suite
/// did not cite (`geo`, `kafka`, `mq`, `q`, `health-dashboard`, `workspaces-web`),
/// so the rule is asserted over the class and not over one recorded page.
#[tokio::test]
async fn every_published_identifier_is_reported_settable_and_read_back() {
    let catalog = reported_catalog().await;

    // (case, identifier) — the identifier's source is the published discovery
    // call this catalog is an observation of (`src/state.rs`,
    // `SEED_SERVICE_CATALOG`), never a derivation from the endpoint-prefix set.
    let rows: [(&str, &str); 38] = [
        ("one character, the model's @length minimum", "q"),
        ("two characters, a service code", "ds"),
        ("two characters, a search service's code", "es"),
        ("three characters, a service code", "ssm"),
        ("three characters, a sign-in service's code", "sso"),
        ("three characters, a supply-chain service's code", "scn"),
        ("four characters, one segment", "rosa"),
        ("five characters, one segment", "flink"),
        ("five characters, a console word", "quick"),
        ("one segment, letters only", "airflow"),
        ("one segment, a workflow service", "deadline"),
        ("one segment, a language service", "comprehend"),
        ("one segment, a longer compound word", "comprehendmedical"),
        ("one segment, a storage service code", "elasticfilesystem"),
        ("one segment, an analytics service code", "elasticmapreduce"),
        ("one segment, a discovery service code", "servicediscovery"),
        ("one segment, a transfer service", "datatransferterminal"),
        ("one segment, a console settings home", "settings"),
        ("one segment, a data-transfer appliance", "snowball"),
        ("one segment, an editor home", "sqlworkbench"),
        ("one segment, a community home", "repostspace"),
        ("one segment, an advertising fabric", "rtbfabric"),
        ("one segment, an agent home", "securityagent"),
        ("one segment, a posture-management home", "securityhubcspm"),
        ("one segment, a developer assistant", "qdeveloper"),
        ("two segments, a health view", "connect-health"),
        ("two segments, a two-letter tail", "security-ir"),
        ("two segments, an agent", "finops-agent"),
        ("three segments, a messaging service", "end-user-messaging"),
        ("three segments, the longest published entry here", "elemental-appliances-software"),
        ("two segments, an inference home", "elemental-inference"),
        // Entries the issue did not cite, so the table is not its list.
        ("a streaming service named by its code", "kafka"),
        ("a location service named by its code", "geo"),
        ("a broker named by its console word", "mq"),
        ("a product home beside a bare service name", "health-dashboard"),
        ("two segments, the second digit-bearing", "workspaces-web"),
        ("one segment, a sustainability home", "sustainability"),
        ("one segment, a transformation home", "transform"),
    ];

    for (case, identifier) in rows {
        assert!(
            is_legal_service(identifier),
            "case {case:?}: this row must itself be a value the model admits, got {identifier:?}"
        );
        assert!(
            catalog.iter().any(|entry| entry == identifier),
            "case {case:?}: expected the published identifier {identifier:?} to be reported by \
             ListServices, got {} entries",
            catalog.len()
        );

        let router = build_router();
        let (status, error_type, accepted) =
            update_customizations(&router, json!({"visibleServices": [identifier]})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: everything ListServices reports must be settable, got {status} \
             [{error_type}] ({accepted}) for {identifier:?}"
        );
        assert_eq!(
            accepted.get("visibleServices"),
            Some(&json!([identifier])),
            "case {case:?}: expected the update to echo [{identifier:?}], got {accepted:?}"
        );

        let (status, _, fetched) = get_customizations(&router).await;
        assert_eq!(
            status, 200,
            "case {case:?}: reading the record back must succeed, got {status} ({fetched})"
        );
        assert_eq!(
            fetched.get("visibleServices"),
            Some(&json!([identifier])),
            "case {case:?}: Get must report what Update stored for {identifier:?}, got {fetched:?}"
        );
    }
}

/// A service home is named ONCE: where two plausible spellings of one service
/// exist — the word a console home is published under and the service's own API
/// service code — the published list names exactly one of them, and the sibling
/// spelling is no entry at all.
///
/// The decision itself, spelling by spelling, is
/// `catalog_published_spellings::one_published_spelling_per_service_home`'s table;
/// what this row set adds is the COUNT: for each of these services the catalog
/// holds exactly one of the two spellings, so a page of it never reports the same
/// service twice.
#[tokio::test]
async fn a_service_home_is_reported_under_exactly_one_of_its_two_spellings() {
    let catalog = whole_catalog(&build_router()).await;

    // (case, the two plausible spellings of one service home)
    let pairs: [(&str, [&str; 2]); 7] = [
        ("AWS Directory Service", ["ds", "directoryservice"]),
        ("Amazon EMR", ["elasticmapreduce", "emr"]),
        ("Amazon EFS", ["elasticfilesystem", "efs"]),
        ("AWS Systems Manager", ["ssm", "systems-manager"]),
        ("IAM Identity Center", ["sso", "singlesignon"]),
        ("AWS Supply Chain", ["scn", "supplychain"]),
        ("Amazon MQ", ["mq", "amazon-mq"]),
    ];

    for (case, spellings) in pairs {
        let reported_spellings: Vec<&str> = spellings
            .iter()
            .copied()
            .filter(|spelling| catalog.iter().any(|entry| entry == spelling))
            .collect();
        assert_eq!(
            reported_spellings.len(),
            1,
            "case {case:?}: exactly one of {spellings:?} is a catalog entry, got \
             {reported_spellings:?} in a catalog of {} entries",
            catalog.len()
        );
    }
}
