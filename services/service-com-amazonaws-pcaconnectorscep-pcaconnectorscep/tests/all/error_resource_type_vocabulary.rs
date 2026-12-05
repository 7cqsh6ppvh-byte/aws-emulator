// SPDX-License-Identifier: CC0-1.0

//! Every error of this service that carries a `ResourceType` reports a word of this service's
//! own closed vocabulary — never a string built from the request.
//!
//! Three of this service's error shapes model that member, and all three document the same
//! domain for it (smithy_query: shapes ResourceNotFoundException, ConflictException,
//! ServiceQuotaExceededException — "The resource type, which can be either `Connector` or
//! `Challenge`"). The rule under test:
//!
//! * a refusal about a resource of this service reports the resource KIND it is about — the kind
//!   a read was addressed at, the kind of the resource a reused `ClientToken` already created,
//!   and the kind the exceeded quota counts;
//! * the one refusal that is NOT about a resource of this service is a create whose REFERENCE
//!   to another resource resolved to nothing: it is about the request member that carried the
//!   reference, so that member's name is the word it reports (smithy_query: operations
//!   CreateConnector, CreateChallenge).
//!
//! Which word a refusal reports therefore follows from what the refusal is ABOUT, and the word
//! always comes from one of those two vocabularies of the service's own.
//!
//! The not-found class is covered row by row in `not_found_subject_vocabulary`; the rows here
//! span the member across all three error classes and both resource kinds, differing along the
//! operation refused, the error class, the kind the refusal is about, the Region and the
//! resource ids.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{self, label, new_router, Answer};
use service_com_amazonaws_pcaconnectorscep_pcaconnectorscep as scep;

/// A Region that is NOT the emulator default, so nothing here passes by a hardcoded one.
const REGION: &str = "eu-west-2";

/// A second Region, so no row's expectation can be met by echoing one Region's values.
const OTHER_REGION: &str = "ap-northeast-1";

/// The resource KINDS a refusal about a resource of this service reports, spelled from the
/// member's own documentation rather than read back out of the service, so a change to either
/// side is a failure rather than a tautology (smithy_query: doc shape ConflictException member
/// ResourceType).
const KIND_CONNECTOR: &str = "Connector";
const KIND_CHALLENGE: &str = "Challenge";

/// The request MEMBER a create reports when the reference it carried resolved to nothing, as
/// the model spells it (smithy_query: operation CreateChallenge).
const MEMBER_CONNECTOR_ARN: &str = "ConnectorArn";

/// Every word this service can put in a `ResourceType`: the two resource kinds, and the two
/// reference members a create resolves. Anything else is a word this service does not speak.
const VOCABULARY: &[&str] = &[
    KIND_CONNECTOR,
    KIND_CHALLENGE,
    MEMBER_CONNECTOR_ARN,
    "CertificateAuthorityArn",
];

/// Private-CA ARNs matching `CertificateAuthorityArn`'s own pattern. Rows name different CAs,
/// so no assertion can pass by echoing one value.
const CA_ARNS: &[&str] = &[
    "arn:aws:acm-pca:eu-west-2:000000000000:certificate-authority/11111111-2222-3333-4444-555555555555",
    "arn:aws:acm-pca:ap-northeast-1:000000000000:certificate-authority/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
    "arn:aws:acm-pca:eu-west-2:000000000000:certificate-authority/0123456f-89ab-cdef-0123-456789abcdef",
    "arn:aws:acm-pca:ap-northeast-1:000000000000:certificate-authority/deadbeef-0000-1111-2222-333344445555",
];

async fn create_connector(router: &MultiServiceRouter, region: &str, request: Value) -> Answer {
    harness::call(router, region, "POST", "/connectors", Some(request)).await
}

async fn create_challenge(router: &MultiServiceRouter, region: &str, request: Value) -> Answer {
    harness::call(router, region, "POST", "/challenges", Some(request)).await
}

/// A connector of `region` the clock has already settled into `ACTIVE`, so it can mint
/// challenges. The due instant is moved through the service's own state rather than slept out.
async fn active_connector(
    router: &MultiServiceRouter,
    engine: &engine::InMemoryEngine,
    region: &str,
    ca_arn: &str,
) -> String {
    let created =
        create_connector(router, region, json!({ "CertificateAuthorityArn": ca_arn })).await;
    assert_eq!(
        created.status, 202,
        "case {ca_arn:?}: expected 202 from CreateConnector, got {} / {:?}",
        created.status, created.body
    );
    let arn = created.text("ConnectorArn");
    harness::release_pending(engine, &arn);
    arn
}

/// Assert `answer` is the modelled refusal `code` with `status`, and that the word it reports as
/// `ResourceType` is `word` — a word of this service's vocabulary, not one built from the ARNs
/// the request carried.
fn assert_resource_type(answer: &Answer, status: u16, code: &str, word: &str, case: &str) {
    assert_eq!(
        (answer.status, answer.error_type.as_str()),
        (status, code),
        "case {case:?}: expected the modelled {status} {code}, got {} / {:?}",
        answer.status,
        answer.body
    );
    let reported = answer.text("ResourceType");
    assert_eq!(
        reported, word,
        "case {case:?}: expected ResourceType {word:?}, got {reported:?}"
    );
    assert!(
        VOCABULARY.contains(&reported.as_str()),
        "case {case:?}: ResourceType must be a word this service speaks ({VOCABULARY:?}), got \
         {reported:?}"
    );
    assert!(
        !reported.contains("arn:"),
        "case {case:?}: ResourceType must not be built from an ARN, got {reported:?}"
    );
}

/// A reused `ClientToken` that stands for a different request is refused over the resource that
/// token ALREADY created, so the kind it reports is that resource's — a connector for the create
/// of a connector, a challenge for the create of a challenge.
#[tokio::test]
async fn a_conflict_reports_the_kind_of_the_resource_the_token_created() {
    // The connector create: the same token with a different private CA reference.
    let (router, _engine) = new_router();
    let first = create_connector(
        &router,
        REGION,
        json!({ "CertificateAuthorityArn": CA_ARNS[0], "ClientToken": "connector-token" }),
    )
    .await;
    assert_eq!(
        first.status, 202,
        "case \"connector token reuse\": expected 202 from the first create, got {} / {:?}",
        first.status, first.body
    );
    let connector = first.text("ConnectorArn");
    let conflict = create_connector(
        &router,
        REGION,
        json!({ "CertificateAuthorityArn": CA_ARNS[2], "ClientToken": "connector-token" }),
    )
    .await;
    assert_resource_type(
        &conflict,
        409,
        "ConflictException",
        KIND_CONNECTOR,
        "connector token reuse",
    );
    assert_eq!(
        conflict.text("ResourceId"),
        connector,
        "case \"connector token reuse\": the conflict is over the connector that token created"
    );

    // The challenge create, in the other Region: the same token naming another connector.
    let (router, engine) = new_router();
    let connector = active_connector(&router, &engine, OTHER_REGION, CA_ARNS[1]).await;
    let other_connector = active_connector(&router, &engine, OTHER_REGION, CA_ARNS[3]).await;
    let first = create_challenge(
        &router,
        OTHER_REGION,
        json!({ "ConnectorArn": connector, "ClientToken": "challenge-token" }),
    )
    .await;
    assert_eq!(
        first.status, 202,
        "case \"challenge token reuse\": expected 202 from the first create, got {} / {:?}",
        first.status, first.body
    );
    let challenge = first
        .challenge("Arn")
        .as_str()
        .expect("the created challenge carries its ARN")
        .to_string();
    let conflict = create_challenge(
        &router,
        OTHER_REGION,
        json!({ "ConnectorArn": other_connector, "ClientToken": "challenge-token" }),
    )
    .await;
    assert_resource_type(
        &conflict,
        409,
        "ConflictException",
        KIND_CHALLENGE,
        "challenge token reuse",
    );
    assert_eq!(
        conflict.text("ResourceId"),
        challenge,
        "case \"challenge token reuse\": the conflict is over the challenge that token created"
    );
}

/// A create refused for an exceeded quota reports the kind the quota COUNTS: connectors for the
/// per-Region connector ceiling, challenges for the per-connector challenge ceiling.
///
/// The records the ceilings count are put in place through the service's own state — each one a
/// clone of a record this service itself created, filed under a freshly minted ARN of its own
/// Region — so the case reaches the ceiling without paying one request per record.
#[tokio::test]
async fn a_quota_refusal_reports_the_kind_the_quota_counts() {
    // The challenge ceiling, counted on one connector.
    let (router, engine) = new_router();
    let connector = active_connector(&router, &engine, REGION, CA_ARNS[0]).await;
    let created = create_challenge(&router, REGION, json!({ "ConnectorArn": connector })).await;
    assert_eq!(
        created.status, 202,
        "case \"challenge quota\": expected 202 from the first create, got {} / {:?}",
        created.status, created.body
    );
    fill_challenges(&engine, &connector);
    let refused = create_challenge(&router, REGION, json!({ "ConnectorArn": connector })).await;
    assert_resource_type(
        &refused,
        402,
        "ServiceQuotaExceededException",
        KIND_CHALLENGE,
        "challenge quota",
    );
    assert_quota_identified(&refused, "challenge quota");

    // The connector ceiling, counted per Region.
    let (router, engine) = new_router();
    let connector = active_connector(&router, &engine, OTHER_REGION, CA_ARNS[1]).await;
    fill_connectors(&engine, OTHER_REGION, &connector);
    let refused = create_connector(
        &router,
        OTHER_REGION,
        json!({ "CertificateAuthorityArn": CA_ARNS[3] }),
    )
    .await;
    assert_resource_type(
        &refused,
        402,
        "ServiceQuotaExceededException",
        KIND_CONNECTOR,
        "connector quota",
    );
    assert_quota_identified(&refused, "connector quota");
}

/// Both other required members of a quota refusal are there and name this service's own quota,
/// so the kind the member reports is read off a refusal that is otherwise complete (smithy_query:
/// shape ServiceQuotaExceededException, whose four members are all required).
fn assert_quota_identified(answer: &Answer, case: &str) {
    assert_eq!(
        answer.text("ServiceCode"),
        scep::state::SERVICE_CODE,
        "case {case:?}: the refusal names the originating service"
    );
    assert!(
        !answer.text("QuotaCode").is_empty(),
        "case {case:?}: the refusal names the quota it is about, got {:?}",
        answer.body
    );
}

/// Fill `connector_arn` up to the per-connector challenge ceiling, by cloning the challenge this
/// service created under it to freshly minted challenge ARNs of that same connector.
fn fill_challenges(engine: &engine::InMemoryEngine, connector_arn: &str) {
    let shared = scep::state::service_state(engine).expect("the service's own state");
    let mut store = shared.lock();
    let connector = store
        .connectors
        .get_mut(connector_arn)
        .expect("the connector this service created");
    let template = connector
        .challenges
        .values()
        .next()
        .expect("the challenge this service created")
        .clone();
    while connector.challenges.len() < scep::state::MAX_CHALLENGES_PER_CONNECTOR {
        let arn = scep::state::challenge_arn(connector_arn, &scep::state::new_uuid());
        let mut record = template.clone();
        record.arn = arn.clone();
        connector.challenges.insert(arn, record);
    }
}

/// Fill `region` up to the per-Region connector ceiling, by cloning the connector this service
/// created there to freshly minted connector ARNs of the same Region.
fn fill_connectors(engine: &engine::InMemoryEngine, region: &str, connector_arn: &str) {
    let shared = scep::state::service_state(engine).expect("the service's own state");
    let mut store = shared.lock();
    let template = store
        .connectors
        .get(connector_arn)
        .expect("the connector this service created")
        .clone();
    while store.connectors_in(region).count() < scep::state::MAX_CONNECTORS {
        let arn = scep::state::connector_arn(region, &scep::state::new_uuid());
        let mut record = template.clone();
        record.arn = arn.clone();
        record.challenges.clear();
        store.connectors.insert(arn, record);
    }
}

/// The contrast the rule rests on, over one and the same missing connector: a call ADDRESSED AT
/// it reports its KIND, and the create that merely REFERENCES it from one of its own members
/// reports that member.
#[tokio::test]
async fn a_not_found_reports_the_kind_addressed_or_the_member_referenced() {
    let (router, _engine) = new_router();
    let missing = scep::state::connector_arn(REGION, &scep::state::new_uuid());

    let read = harness::call(
        &router,
        REGION,
        "GET",
        &format!("/connectors/{}", label(&missing)),
        None,
    )
    .await;
    assert_resource_type(
        &read,
        404,
        "ResourceNotFoundException",
        KIND_CONNECTOR,
        "a read addressed at a connector that does not exist",
    );

    let create = create_challenge(&router, REGION, json!({ "ConnectorArn": missing })).await;
    assert_resource_type(
        &create,
        404,
        "ResourceNotFoundException",
        MEMBER_CONNECTOR_ARN,
        "a create whose connector reference resolves to nothing",
    );
    assert_eq!(
        (create.text("ResourceId"), create.message().to_string()),
        (
            missing.clone(),
            format!("{MEMBER_CONNECTOR_ARN} was not found: {missing}.")
        ),
        "case \"a create whose connector reference resolves to nothing\": the refusal names the \
         ARN the request supplied and the member it arrived in, got {:?}",
        create.body
    );
}

/// The words the service EXPORTS for the two vocabularies are the words the model spells, so no
/// error of this service can report a kind or a member the API does not name.
#[test]
fn the_vocabularies_are_the_words_the_model_spells() {
    for (what, exported, expected) in [
        (
            "the connector kind",
            scep::state::RESOURCE_TYPE_CONNECTOR,
            KIND_CONNECTOR,
        ),
        (
            "the challenge kind",
            scep::state::RESOURCE_TYPE_CHALLENGE,
            KIND_CHALLENGE,
        ),
        (
            "the connector reference member",
            scep::state::MEMBER_CONNECTOR_ARN,
            MEMBER_CONNECTOR_ARN,
        ),
        (
            "the private CA reference member",
            scep::state::MEMBER_CERTIFICATE_AUTHORITY_ARN,
            "CertificateAuthorityArn",
        ),
    ] {
        assert_eq!(
            exported, expected,
            "case {what:?}: the service must spell this word as the model does, got {exported:?}"
        );
    }
}
