// SPDX-License-Identifier: CC0-1.0

//! What a domain the control plane reports SETTLED serves the next call a client issues.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service, and every data-plane request to the
//! ADDRESS the control plane published for the domain, dialled exactly as a client dials it —
//! so what is asserted is what a client sees. The control-plane harness comes from
//! [`super::domain_lifecycle`], the index calls from [`super::index_registry`],
//! [`super::index_schema_updates`] and [`super::index_deletion`], and the session, policy and
//! published-address helpers from [`super::published_domain_address`]; this suite adds no
//! second copy of any of them.
//!
//! `DomainStatus$Processing` is "true if OpenSearch Service is processing configuration
//! changes, false if the configuration is active" and `DomainStatus$Endpoint` is "the
//! domain-specific endpoint used to submit index, search, and data upload requests", so a
//! domain reporting `Processing=false` with an `Endpoint` is one the service says is READY.
//! The rule under test: such a domain serves the NEXT call a client issues, on both surfaces
//! that readiness is about —
//!
//! * the index-management operations are ACCEPTED on that call (`CreateIndex` answers
//!   `CREATED`, `UpdateIndex` `UPDATED`, `DeleteIndex` `DELETED`, and a read echoes the
//!   schema the write persisted) rather than answered the dependency failure that says the
//!   domain cannot take the work, so a client never retries a refusal that would pass;
//! * and the domain's own REST endpoint ADMITS the principal its `AccessPolicies` allows on
//!   that call rather than refusing it, while refusing the one an explicit `Deny` names with
//!   IAM's own sentence — and that refusal changes nothing a later caller reads.
//!
//! So the only refusals left on a ready domain are the ATTRIBUTABLE ones: a schema that
//! names an analysis component the cluster cannot be handed, and a principal the policy
//! denies. Asserted over SETS of inputs: the index sequence over three engine releases the
//! surface is served on (the oldest one that serves it, one later release and the newest the
//! service publishes), and the data plane over both principals and over two paths and
//! methods each.

use serde_json::{json, Value};
use service_com_amazonaws_opensearch_amazonopensearchservice::state::{
    self, published_engine_versions, INDEX_MANAGEMENT_ENGINE_VERSION, INDEX_STATUS_CREATED,
    INDEX_STATUS_DELETED, INDEX_STATUS_UPDATED,
};

use super::domain_lifecycle::{error_code, poll_until, string_member, Emulator, REGION};
use super::index_deletion::delete as delete_index;
use super::index_registry::{create as create_index, get as get_index};
use super::index_schema_updates::update as update_index;
use super::published_domain_address::{
    at_address, given_role_policy, given_session, published_endpoint, refusal_message, role_arn,
    session_arn,
};

/// The status and wire code `DependencyFailureException` carries — the refusal a client would
/// have to RETRY, and so the one a ready domain must not answer an index call with.
/// `@httpError(424)` (`smithy_query(query="shape",shape="DependencyFailureException")`).
const DEPENDENCY_FAILURE_STATUS: u16 = 424;
const DEPENDENCY_FAILURE: &str = "DependencyFailureException";

/// The name an index write defines its analyzer under, and the one a case defines it under to
/// be refused: a name carrying characters outside ASCII is one the domain's cluster cannot be
/// handed, whatever script they come from.
const ASCII_ANALYZER: &str = "s2r_ready_analyzer";
const NON_ASCII_ANALYZER: &str = "índice_анализатор_分析";

/// The schema an index is created with: a custom analyzer defined under `analyzer` and a
/// field mapped through it, which is the shape a client configures text analysis with.
fn analysed_schema(analyzer: &str) -> Value {
    json!({
        "settings": {
            "index": {
                "analysis": {
                    "analyzer": { analyzer: { "type": "custom", "tokenizer": "standard" } }
                }
            }
        },
        "mappings": { "properties": { "title": { "type": "text", "analyzer": analyzer } } }
    })
}

/// Create the domain `name` on `engine_version` and wait until the control plane reports it
/// READY — `Processing=false` with an `Endpoint` published — answering the address it
/// published.
///
/// What this waits for is the CONDITION the control plane publishes, never a stretch of the
/// clock: the domain rests in its creation window until the clock the service owes it makes
/// the cluster due, and a client watches for exactly these two members.
async fn ready_domain(
    emulator: &Emulator,
    name: &str,
    engine_version: &str,
    access_policies: Option<String>,
    case: &str,
) -> String {
    let mut body = json!({
        "DomainName": name,
        "EngineVersion": engine_version,
        "ClusterConfig": { "InstanceType": "t3.small.search", "InstanceCount": 1 },
        "EBSOptions": { "EBSEnabled": true, "VolumeType": "gp3", "VolumeSize": 10 },
    });
    if let Some(policies) = access_policies {
        body.as_object_mut()
            .unwrap_or_else(|| panic!("case {case}: the create body is an object"))
            .insert("AccessPolicies".to_string(), Value::String(policies));
    }
    let created = emulator.create(body).await;
    assert_eq!(
        created.status, 200,
        "case {case}: expected CreateDomain to answer 200, got {} with {:?}",
        created.status, created.body
    );

    poll_until(case, || async {
        let reported = emulator.describe(name).await.body["DomainStatus"].clone();
        reported["Processing"].as_bool() == Some(false) && reported["Endpoint"].is_string()
    })
    .await;
    published_endpoint(emulator, name, case).await
}

/// RULE: every index-management call on a domain the control plane reports ready is served on
/// the FIRST call a client issues — no dependency failure it would have to retry — and the
/// one refusal left is the attributable one: a schema defining an analysis component under a
/// name the cluster cannot be handed, which is refused as often as it is sent and creates
/// nothing.
#[tokio::test]
async fn an_index_call_on_a_ready_domain_is_served_on_the_first_call() {
    let emulator = Emulator::new();

    // The releases the surface is served on, spanning the bound: the oldest release that
    // serves these operations at all (the service's own floor), a later release of that line,
    // and the NEWEST release the service publishes, read off the published catalog rather
    // than written out here.
    let newest = published_engine_versions()
        .first()
        .copied()
        .expect("the service publishes a catalog of engine versions")
        .to_string();
    let releases = [
        INDEX_MANAGEMENT_ENGINE_VERSION.to_string(),
        "OpenSearch_2.19".to_string(),
        newest,
    ];

    for (index, release) in releases.iter().enumerate() {
        let domain = format!("ready-index-{index}");
        let case = format!("a domain running {release}");
        ready_domain(&emulator, &domain, release, None, &case).await;

        // The FIRST create a client issues after that readiness is ACCEPTED: one call, one
        // verdict, nothing to retry.
        let name = "ready-index";
        let schema = analysed_schema(ASCII_ANALYZER);
        let created = create_index(
            &emulator,
            &domain,
            json!({ "IndexName": name, "IndexSchema": &schema }),
        )
        .await;
        assert_eq!(
            (created.status, error_code(&created).as_str()),
            (200, ""),
            "case {case}: expected the first CreateIndex to be served, got {} with {:?}",
            created.status,
            created.body
        );
        assert_eq!(
            string_member(&created.body, "Status", &case),
            INDEX_STATUS_CREATED,
            "case {case}: expected the create to report the index created, got {:?}",
            created.body
        );

        // And it persisted the schema the request carried: the read echoes it under the index
        // the request named, analysis settings and field mapping alike.
        let read = get_index(&emulator, &domain, name).await;
        assert_eq!(
            read.status, 200,
            "case {case}: expected GetIndex to be served, got {} with {:?}",
            read.status, read.body
        );
        assert_eq!(
            read.body["IndexSchema"][name], schema,
            "case {case}: expected the stored schema echoed under the index name, got {:?}",
            read.body
        );

        // The next call a client issues — an update of the mappings alone — is served too.
        let added = json!({
            "mappings": { "properties": { "body": { "type": "text", "analyzer": ASCII_ANALYZER } } }
        });
        let updated = update_index(&emulator, &domain, name, &added).await;
        assert_eq!(
            string_member(&updated.body, "Status", &case),
            INDEX_STATUS_UPDATED,
            "case {case}: expected the update to be served, got {} with {:?}",
            updated.status,
            updated.body
        );

        // The one refusal left is ATTRIBUTABLE to the request: a component named outside
        // ASCII is one the cluster cannot be handed, so the create is refused as often as it
        // is sent — a client cannot tell a transient refusal from this one if a ready domain
        // answers both.
        let refused_name = "ready-index-refused";
        let refused_schema = analysed_schema(NON_ASCII_ANALYZER);
        for attempt in 0..2 {
            let refused = create_index(
                &emulator,
                &domain,
                json!({ "IndexName": refused_name, "IndexSchema": &refused_schema }),
            )
            .await;
            assert_eq!(
                (refused.status, error_code(&refused).as_str()),
                (DEPENDENCY_FAILURE_STATUS, DEPENDENCY_FAILURE),
                "case {case}, attempt {attempt}: expected the dependency failure, got {} with \
                 {:?}",
                refused.status,
                refused.body
            );
            assert_eq!(
                string_member(&refused.body, "message", &case),
                state::DOMAIN_UNAVAILABLE,
                "case {case}, attempt {attempt}: expected the service's dependency sentence, \
                 got {:?}",
                refused.body
            );
        }
        let missing = get_index(&emulator, &domain, refused_name).await;
        assert_eq!(
            error_code(&missing),
            "ResourceNotFoundException",
            "case {case}: expected the refused create to leave no index, got {} with {:?}",
            missing.status,
            missing.body
        );
        assert_eq!(
            string_member(&missing.body, "message", &case),
            format!("Resource index {refused_name} does not exist"),
            "case {case}: expected the refusal to name the index read, got {:?}",
            missing.body
        );

        // And the delete is served on the call that asks for it, leaving the name free for
        // the next create.
        let deleted = delete_index(&emulator, &domain, name).await;
        assert_eq!(
            string_member(&deleted.body, "Status", &case),
            INDEX_STATUS_DELETED,
            "case {case}: expected the delete to be served, got {} with {:?}",
            deleted.status,
            deleted.body
        );
        let recreated = create_index(
            &emulator,
            &domain,
            json!({ "IndexName": name, "IndexSchema": &schema }),
        )
        .await;
        assert_eq!(
            string_member(&recreated.body, "Status", &case),
            INDEX_STATUS_CREATED,
            "case {case}: expected the deleted name to be reusable, got {} with {:?}",
            recreated.status,
            recreated.body
        );
    }
}

/// The role whose data-plane requests the access policy ALLOWS, the role it DENIES, the
/// access key id each one's session carries, and the session name both carry.
const ALLOWED_ROLE: &str = "ready-plane-writer";
const ALLOWED_KEY: &str = "ASIAEXAMPLEREADY0001";
const DENIED_ROLE: &str = "ready-plane-denied";
const DENIED_KEY: &str = "ASIAEXAMPLEREADY0002";
const SESSION: &str = "ready-session";

/// An identity-based policy allowing every data-plane action of this service, so what is left
/// to decide each request is the domain's own access policy.
fn data_plane_grant() -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": "es:ESHttp*", "Resource": "*" }],
    })
}

/// The access policy the domain carries: one role allowed and one denied, both on every path
/// of the one domain — the shape a deployment states a domain's resource policy in.
fn allow_and_deny(domain: &str) -> String {
    let resource = format!(
        "arn:aws:es:{REGION}:{}:domain/{domain}/*",
        ::engine::emulator_account_id()
    );
    json!({
        "Version": "2012-10-17",
        "Statement": [
            {
                "Effect": "Allow",
                "Principal": { "AWS": role_arn(ALLOWED_ROLE) },
                "Action": "es:ESHttp*",
                "Resource": resource,
            },
            {
                "Effect": "Deny",
                "Principal": { "AWS": role_arn(DENIED_ROLE) },
                "Action": "es:ESHttp*",
                "Resource": resource,
            },
        ],
    })
    .to_string()
}

/// RULE: the domain's REST endpoint admits the principal its `AccessPolicies` allows on the
/// FIRST request after the control plane reports the domain ready — no refusal to wait out —
/// refuses the principal an explicit `Deny` names with IAM's own sentence, and that refusal
/// leaves what the allowed principal wrote exactly as it was.
#[tokio::test]
async fn the_published_endpoint_admits_the_allowed_principal_on_the_first_request() {
    let emulator = Emulator::new();
    let domain = "ready-plane";
    given_session(&emulator, ALLOWED_ROLE, SESSION, ALLOWED_KEY);
    given_session(&emulator, DENIED_ROLE, SESSION, DENIED_KEY);
    given_role_policy(&emulator, ALLOWED_ROLE, data_plane_grant());
    given_role_policy(&emulator, DENIED_ROLE, data_plane_grant());

    let case = "a domain whose access policy allows one role and denies another";
    let address = ready_domain(
        &emulator,
        domain,
        "OpenSearch_2.11",
        Some(allow_and_deny(domain)),
        case,
    )
    .await;

    // The FIRST request the allowed principal sends is served: the readiness the control
    // plane published is the readiness of the data plane too.
    let health = at_address(&emulator, &address, ALLOWED_KEY, "GET", "/_cluster/health", None).await;
    assert_eq!(
        health.status, 200,
        "case {case}: expected the allowed principal's first read to be served, got {} with \
         {:?}",
        health.status, health.body
    );
    assert!(
        health.body["cluster_name"].is_string(),
        "case {case}: expected the cluster's own health document, got {:?}",
        health.body
    );

    // So is its write, and the document it wrote reads back.
    let written = at_address(
        &emulator,
        &address,
        ALLOWED_KEY,
        "PUT",
        "/ready-docs/_doc/1",
        Some(json!({ "title": "admitted" })),
    )
    .await;
    assert_eq!(
        (written.status, written.body["result"].as_str()),
        (201, Some("created")),
        "case {case}: expected the allowed principal's write to be served, got {} with {:?}",
        written.status,
        written.body
    );

    // The DENIED principal is refused, whichever of its requests it sends, with the sentence
    // AWS's own authorization layer refuses one with: the principal that signed, the
    // `es:ESHttp*` action its METHOD asks for, and the rule that refused.
    let refused: [(&str, &str, &str); 2] = [
        ("the health read the policy denies", "GET", "/_cluster/health"),
        ("the document read the policy denies", "GET", "/ready-docs/_doc/1"),
    ];
    for (refused_case, method, path) in refused {
        let answer = at_address(&emulator, &address, DENIED_KEY, method, path, None).await;
        assert_eq!(
            answer.status, 403,
            "case {refused_case}: expected 403, got {} with {:?}",
            answer.status, answer.body
        );
        let message = refusal_message(&answer);
        assert!(
            message.starts_with(&format!(
                "User: {} is not authorized to perform: es:",
                session_arn(DENIED_ROLE, SESSION)
            )),
            "case {refused_case}: expected the refusal to name the signing session and the \
             action, got {message:?}"
        );
        assert!(
            message.ends_with(" with an explicit deny in a resource-based policy"),
            "case {refused_case}: expected the explicit-deny clause, got {message:?}"
        );
        assert!(
            !answer.body.to_string().contains("admitted"),
            "case {refused_case}: expected the refusal to carry no document content, got {:?}",
            answer.body
        );
    }

    // And the refused reads changed nothing: the allowed principal still reads the document
    // it wrote, source intact.
    let again = at_address(
        &emulator,
        &address,
        ALLOWED_KEY,
        "GET",
        "/ready-docs/_doc/1",
        None,
    )
    .await;
    assert_eq!(
        (again.status, again.body["_source"]["title"].as_str()),
        (200, Some("admitted")),
        "case {case}: expected the document to survive the refused reads, got {} with {:?}",
        again.status,
        again.body
    );
}
