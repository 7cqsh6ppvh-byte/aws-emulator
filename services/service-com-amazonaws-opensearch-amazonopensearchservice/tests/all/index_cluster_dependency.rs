// SPDX-License-Identifier: CC0-1.0

//! What the index API answers while the domain's CLUSTER is not up yet, driven over the real
//! wire path — a `restJson1` request through the multi-service router into the mounted
//! service — so what is asserted is what a client sees.
//!
//! ONE rule, over every operation of that API and over every document a caller can send one:
//!
//! > an index lives on the domain's own cluster, so a domain whose nodes are still being
//! > provisioned has nothing that could serve `CreateIndex`, `GetIndex`, `UpdateIndex` or
//! > `DeleteIndex`: each is refused with the modelled `DependencyFailureException` (HTTP 424)
//! > and the service's dependency sentence, AFTER the software-version gate — which is a
//! > statement about the domain's engine, true however long a caller waits — and BEFORE any
//! > rule about the request's own `IndexSchema` or about the index it names. Once the cluster
//! > is up the very same call is served, or refused by the rule its own document breaks.
//!
//! Why the order matters to a caller: `DependencyFailureException` is a condition that
//! passes, so a client retries it, while a `ValidationException` is a verdict on the request
//! that no retry can change. A caller told its schema is unsupported by a service that never
//! looked at the schema abandons work that would have been served moments later.
//!
//! The rows span what the rule generalises over: the four operations, the engine releases
//! that serve them (the oldest and the newest the catalog publishes), and the documents a
//! write can carry — one both writes accept, and three refused, once the cluster is up, by
//! three DIFFERENT rules of the service's own — so what is pinned is that the dependency
//! speaks first whatever the document says.
//!
//! The harness and the per-operation helpers come from [`super::domain_lifecycle`],
//! [`super::index_registry`], [`super::index_schema_updates`] and [`super::index_deletion`];
//! this suite adds no second copy of any of them.

use serde_json::{json, Value};
use service_com_amazonaws_opensearch_amazonopensearchservice::state;

use super::domain_lifecycle::{
    error_code, provisioning_in_flight, settled_domain, string_member, Answer, Emulator,
};
use super::index_deletion::delete as delete_index;
use super::index_registry::{create as create_index, get as get_index, stored_names};
use super::index_schema_updates::update as update_index;

/// The status this service answers a dependency failure on, and the code that shape carries
/// on the wire: `DependencyFailureException` is `@httpError(424)`
/// (`smithy_query(query="shape",shape="DependencyFailureException")`).
const DEPENDENCY_FAILURE_STATUS: u16 = 424;
const DEPENDENCY_FAILURE: &str = "DependencyFailureException";

/// The status a verdict on the REQUEST is answered on, and its wire code:
/// `ValidationException` is `@httpError(400)`.
const VALIDATION_STATUS: u16 = 400;
const VALIDATION: &str = "ValidationException";

/// The index every row addresses. Nothing creates it while the cluster is down, which is
/// what makes the read and the delete rows reach the gate rather than an index lookup.
const INDEX: &str = "dependency-probe-index";

/// One `IndexSchema` a row sends, and what a SERVING cluster answers the two writes that
/// carry it — the rule the document breaks, or nothing where the write accepts it.
struct Document {
    case: &'static str,
    schema: Value,
    /// What `CreateIndex` answers once the cluster is up: the rule the document breaks, or
    /// `None` where the create accepts it.
    create_refusal: Option<String>,
    /// What `UpdateIndex` answers once the cluster is up, where that rule is one of its own.
    update_refusal: Option<String>,
}

/// The documents the rows carry: one both writes accept, one the UPDATE refuses with a
/// sentence of its own (the index settings it does not write, which the create stores
/// happily), and two the schema check of both writes refuses with two further sentences — a
/// document that is not a set of sections at all, and a mapping naming a field type the
/// engine has no mapper for. Each sentence is the service's own
/// ([`state::INDEX_SETTINGS_UPDATE_UNSUPPORTED`] and the two the schema check states), so a
/// row cannot drift from the wording the handlers answer.
fn documents() -> Vec<Document> {
    let malformed = "IndexSchema must be a JSON object of index schema sections.";
    let unmapped = "IndexSchema.mappings.properties.title.type must name one of the field types \
                    this engine maps, not \"wobble\".";
    vec![
        Document {
            case: "a mapping both writes accept",
            schema: json!({ "mappings": { "properties": { "title": { "type": "text" } } } }),
            create_refusal: None,
            update_refusal: None,
        },
        Document {
            case: "a settings section the update does not write",
            schema: json!({ "settings": { "index": { "number_of_shards": 1 } } }),
            create_refusal: None,
            update_refusal: Some(state::INDEX_SETTINGS_UPDATE_UNSUPPORTED.to_string()),
        },
        Document {
            case: "a document that is not a set of sections",
            schema: json!("mappings"),
            create_refusal: Some(malformed.to_string()),
            update_refusal: Some(malformed.to_string()),
        },
        Document {
            case: "a mapping naming a field type the engine has no mapper for",
            schema: json!({ "mappings": { "properties": { "title": { "type": "wobble" } } } }),
            create_refusal: Some(unmapped.to_string()),
            update_refusal: Some(unmapped.to_string()),
        },
    ]
}

/// The four operations of the index API, each as the call a row makes with one document.
///
/// `GetIndex` and `DeleteIndex` carry no document, so they make the same call on every row:
/// that they are refused alike is what shows the gate is answered before the index the
/// request names is looked up.
async fn index_api(
    emulator: &Emulator,
    domain: &str,
    schema: &Value,
) -> Vec<(&'static str, Answer)> {
    vec![
        (
            "CreateIndex",
            create_index(
                emulator,
                domain,
                json!({ "IndexName": INDEX, "IndexSchema": schema }),
            )
            .await,
        ),
        ("GetIndex", get_index(emulator, domain, INDEX).await),
        (
            "UpdateIndex",
            update_index(emulator, domain, INDEX, schema).await,
        ),
        ("DeleteIndex", delete_index(emulator, domain, INDEX).await),
    ]
}

/// Assert `answer` is the dependency failure the service answers work its cluster could not
/// be handed with: the modelled shape, the status the model gives it, and the whole fixed
/// sentence.
fn assert_dependency_failure(answer: &Answer, case: &str) {
    assert_eq!(
        (answer.status, error_code(answer).as_str()),
        (DEPENDENCY_FAILURE_STATUS, DEPENDENCY_FAILURE),
        "case {case}: expected {DEPENDENCY_FAILURE_STATUS} {DEPENDENCY_FAILURE}, got {} with \
         {:?}",
        answer.status,
        answer.body
    );
    assert_eq!(
        string_member(&answer.body, "message", case),
        state::DOMAIN_UNAVAILABLE,
        "case {case}: expected the service's dependency sentence, got {:?}",
        answer.body
    );
}

/// The engine releases the rule is asserted on: the oldest release that serves the index API
/// and the newest the catalog publishes, read off the published catalog rather than written
/// out, so a release added to it needs nothing restated here.
fn serving_versions() -> Vec<String> {
    let newest = state::published_engine_versions()
        .into_iter()
        .rfind(|version| state::serves_index_management(version))
        .map(str::to_string)
        .expect("the catalog publishes a release that serves the index API");
    let mut versions = vec![state::INDEX_MANAGEMENT_ENGINE_VERSION.to_string()];
    if newest != versions[0] {
        versions.push(newest);
    }
    versions
}

/// RULE: while the domain's cluster is not up, every operation of the index API is refused
/// with the modelled dependency failure and its fixed sentence, whatever document the
/// request carries — and once the cluster is up the same call is served, or refused by the
/// rule its own document breaks.
#[tokio::test]
async fn the_index_api_refuses_a_domain_whose_cluster_is_not_up_yet() {
    let emulator = Emulator::new();

    for (version_at, version) in serving_versions().into_iter().enumerate() {
        for (document_at, document) in documents().into_iter().enumerate() {
            // A domain of its own per row, so every row's calls are made inside the window
            // the clock owes that domain's provisioning rather than after an earlier row's.
            let domain = format!("cluster-dep-{version_at}-{document_at}");
            let created = emulator
                .create(json!({ "DomainName": domain, "EngineVersion": version }))
                .await;
            assert_eq!(
                created.status, 200,
                "case CreateDomain({domain:?}, {version}): expected 200, got {} with {:?}",
                created.status, created.body
            );
            assert_eq!(
                created.body["DomainStatus"]["DomainProcessingStatus"].as_str(),
                Some(state::PROCESSING_STATUS_CREATING),
                "case CreateDomain({domain:?}, {version}): the create answers a domain whose \
                 cluster is still being provisioned, got {:?}",
                created.body
            );
            // The rows are about the state a domain being provisioned rests in, so the record
            // is left resting in it: the clock owes the provisioning a create starts from the
            // instant that create answers, so the calls below would otherwise find the
            // cluster up.
            provisioning_in_flight(&emulator, &domain);
            for (operation, answer) in index_api(&emulator, &domain, &document.schema).await {
                assert_dependency_failure(
                    &answer,
                    &format!("{operation}({version}, {}) while provisioning", document.case),
                );
            }

            // Nothing was written while the cluster was down: the refused create stored no
            // index, so the domain holds none once its cluster is up.
            settled_domain(&emulator, &domain).await;
            let stored = stored_names(&emulator, &domain, document.case);
            assert!(
                stored.is_empty(),
                "case {}({version}): a refused create stores nothing, got {stored:?}",
                document.case
            );

            // And past the gate the SAME document is judged on its own merits: served, or
            // refused by the rule it breaks — never with the dependency sentence.
            let past = index_api(&emulator, &domain, &document.schema).await;
            for (operation, answer) in &past {
                let case = format!("{operation}({version}, {}) once up", document.case);
                assert_ne!(
                    (answer.status, error_code(answer).as_str()),
                    (DEPENDENCY_FAILURE_STATUS, DEPENDENCY_FAILURE),
                    "case {case}: a cluster that is up serves the call, got {:?}",
                    answer.body
                );
            }
            // Which rule that is, per write, where the document breaks one: the create's own
            // judgement of the document, and the update's — the arm the recorded instance of
            // this defect reached, where the dependency had hidden the update's own sentence.
            for (operation, expected) in [
                ("CreateIndex", &document.create_refusal),
                ("UpdateIndex", &document.update_refusal),
            ] {
                let Some((_, answer)) = past.iter().find(|(named, _)| *named == operation) else {
                    continue;
                };
                let case = format!("{operation}({version}, {}) once up", document.case);
                match expected {
                    Some(sentence) => assert_eq!(
                        (
                            answer.status,
                            error_code(answer).as_str(),
                            string_member(&answer.body, "message", &case),
                        ),
                        (VALIDATION_STATUS, VALIDATION, sentence.clone()),
                        "case {case}: expected the rule the document breaks, got {:?}",
                        answer.body
                    ),
                    None => assert_eq!(
                        answer.status, 200,
                        "case {case}: expected the write to be served, got {} with {:?}",
                        answer.status, answer.body
                    ),
                }
            }
        }
    }
}

/// RULE (the order of the two gates): the software-version gate is a statement about the
/// domain's ENGINE, so a domain whose engine does not serve the index API is answered that
/// gate's own sentence even while its cluster is still being provisioned — and still is once
/// the cluster is up, because waiting cannot change the engine.
#[tokio::test]
async fn the_version_gate_speaks_before_the_cluster_dependency() {
    let emulator = Emulator::new();

    // One row per release the index API is not offered on, read off the published catalog:
    // both engine types the service offers and releases of the supporting one behind the
    // bound the feature arrives at.
    let gated: Vec<&str> = state::published_engine_versions()
        .into_iter()
        .filter(|version| !state::serves_index_management(version))
        .collect();
    assert!(
        gated.len() >= 2,
        "the catalog must publish releases the index API is not offered on, got {gated:?}"
    );

    for (at, version) in gated.iter().enumerate() {
        let domain = format!("gate-order-{at}");
        let created = emulator
            .create(json!({ "DomainName": domain, "EngineVersion": version }))
            .await;
        assert_eq!(
            created.status, 200,
            "case CreateDomain({domain:?}, {version}): expected 200, got {} with {:?}",
            created.status, created.body
        );

        // Inside the provisioning window, where the cluster dependency would otherwise
        // speak: the answer is the version gate's sentence, on the status its shape carries.
        for (operation, answer) in index_api(
            &emulator,
            &domain,
            &json!({ "mappings": { "properties": { "title": { "type": "text" } } } }),
        )
        .await
        {
            let case = format!("{operation}({version}) while provisioning");
            assert_eq!(
                (
                    answer.status,
                    error_code(&answer).as_str(),
                    string_member(&answer.body, "message", &case),
                ),
                (
                    VALIDATION_STATUS,
                    VALIDATION,
                    state::INDEX_MANAGEMENT_UNSUPPORTED.to_string(),
                ),
                "case {case}: expected the version gate to speak first, got {:?}",
                answer.body
            );
        }
    }

    // And once every one of those domains is up, the same calls answer the same sentence:
    // the gate is about the engine, so nothing the clock does changes it.
    for (at, version) in gated.iter().enumerate() {
        let domain = format!("gate-order-{at}");
        settled_domain(&emulator, &domain).await;
        for (operation, answer) in index_api(
            &emulator,
            &domain,
            &json!({ "mappings": { "properties": { "title": { "type": "text" } } } }),
        )
        .await
        {
            let case = format!("{operation}({version}) once up");
            assert_eq!(
                string_member(&answer.body, "message", &case),
                state::INDEX_MANAGEMENT_UNSUPPORTED,
                "case {case}: expected the one gate sentence, got {:?}",
                answer.body
            );
        }
    }
}
