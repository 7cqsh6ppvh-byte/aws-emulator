// SPDX-License-Identifier: CC0-1.0

//! A create's unresolvable-reference refusal names the request MEMBER, whatever made that
//! reference unresolvable.
//!
//! The rule: a create of this service that cannot resolve a reference one of its OTHER members
//! carried answers the modelled 404 `ResourceNotFoundException` (smithy_query: operations
//! CreateConnector, CreateChallenge) naming that member — the same word opening the `Message`
//! and carried as `ResourceType` — over the ARN the request supplied as `ResourceId`. The
//! resource the call is ABOUT is the one it would have created, so what the refusal reports is
//! the parameter of the caller's own request that named nothing; a call addressed AT one of
//! this service's resources names the resource KIND instead.
//!
//! Which word a create reports therefore follows from the standpoint alone and NOT from how the
//! reference came to resolve to nothing. The rows here span that: a reference nothing was ever
//! created under, one named beside records the store does hold, and — the case no other suite
//! covers — a reference that RESOLVED for the very same request a moment earlier and was then
//! taken away through the owning service's own front door: a private certificate authority
//! permanently deleted in Amazon Web Services Private CA, and a connector deleted here and torn
//! down. A reference is resolved on every call, so the second call of the identical request is
//! refused where the first succeeded — and both halves of that pair are asserted, so no row can
//! pass against a service that refuses the create whatever it is handed.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{self, label, Answer};
use service_com_amazonaws_pcaconnectorscep_pcaconnectorscep as scep;

/// A Region that is NOT the one this emulator serves by default, so nothing here passes by a
/// hardcoded one.
const REGION: &str = "eu-central-1";

/// A second Region, so no row's expectation can be met by echoing one Region's values.
const OTHER_REGION: &str = "ap-southeast-2";

/// The canonical emulator account id every ARN of this service carries.
const ACCOUNT: &str = "000000000000";

/// The two resource KINDS a call ADDRESSED AT a resource of this service reports, spelled from
/// the member's own documentation (smithy_query: doc shape ResourceNotFoundException member
/// ResourceType — "The resource type, which can be either `Connector` or `Challenge`") rather
/// than read back out of the service, so a change to either side is a failure rather than a
/// tautology.
const KIND_CONNECTOR: &str = "Connector";
const KIND_CHALLENGE: &str = "Challenge";
const KINDS: &[&str] = &[KIND_CONNECTOR, KIND_CHALLENGE];

/// The request members that carry the reference each create resolves, as the model spells them
/// (smithy_query: operations CreateConnector, CreateChallenge).
const MEMBER_CERTIFICATE_AUTHORITY_ARN: &str = "CertificateAuthorityArn";
const MEMBER_CONNECTOR_ARN: &str = "ConnectorArn";

/// The sentence the rule requires, spelled here independently of the service's own helper.
fn expected_message(word: &str, resource_id: &str) -> String {
    format!("{word} was not found: {resource_id}.")
}

/// A private-CA ARN of exactly the form `CertificateAuthorityArn`'s own pattern requires.
fn ca_arn(region: &str, id: &str) -> String {
    format!("arn:aws:acm-pca:{region}:{ACCOUNT}:certificate-authority/{id}")
}

/// A connector ARN of exactly the form `ConnectorArn`'s own pattern requires.
fn connector_arn(region: &str, id: &str) -> String {
    format!("arn:aws:pca-connector-scep:{region}:{ACCOUNT}:connector/{id}")
}

/// An emulator holding this service AND Amazon Web Services Private CA over one shared engine,
/// which is what the assembled emulator mounts: `CreateConnector` resolves the CA its
/// `CertificateAuthorityArn` references against that service's own read, so every case here
/// needs that service answering.
fn emulator_with_private_ca() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signature verification is the emulator's own concern and is exercised elsewhere; these
    // cases are about this service's behaviour.
    router.set_request_authentication(false);
    router.register_service(scep::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(
        service_com_amazonaws_acmpca_acmprivateca::EmulatedService::new(Arc::clone(&engine)),
    );
    (router, engine)
}

/// One `CreateConnector` call.
async fn create_connector(router: &MultiServiceRouter, region: &str, request: Value) -> Answer {
    harness::call(router, region, "POST", "/connectors", Some(request)).await
}

/// One `CreateChallenge` call.
async fn create_challenge(router: &MultiServiceRouter, region: &str, connector: &str) -> Answer {
    harness::call(
        router,
        region,
        "POST",
        "/challenges",
        Some(json!({ MEMBER_CONNECTOR_ARN: connector })),
    )
    .await
}

/// A connector created from `ca_arn` and settled into the status a challenge requires, so the
/// reference a later row names is one that genuinely resolved.
async fn active_connector(
    router: &MultiServiceRouter,
    engine: &engine::InMemoryEngine,
    region: &str,
    case: &str,
    ca_arn: &str,
) -> String {
    let created = create_connector(
        router,
        region,
        json!({ MEMBER_CERTIFICATE_AUTHORITY_ARN: ca_arn }),
    )
    .await;
    assert_eq!(
        (created.status, created.error_type.as_str()),
        (202, ""),
        "case {case:?}: expected 202 from CreateConnector on the CA {ca_arn:?}, got {} / {:?}",
        created.status,
        created.body
    );
    let arn = created.text("ConnectorArn");
    harness::release_pending(engine, &arn);
    arn
}

/// How many connectors this Region holds, read through `ListConnectors` — the service's own
/// report, so a row's "nothing was admitted" claim rests on a read rather than on the store.
async fn connector_count(router: &MultiServiceRouter, region: &str, case: &str) -> usize {
    let listed = harness::call(router, region, "GET", "/connectors", None).await;
    assert_eq!(
        listed.status, 200,
        "case {case:?}: expected 200 from ListConnectors, got {} / {:?}",
        listed.status, listed.body
    );
    listed.count("Connectors")
}

/// Assert `answer` is the refusal a create answers an unresolvable reference with: the modelled
/// 404, the supplied ARN as `ResourceId`, and the request `member` that carried it both opening
/// the sentence and carried as `ResourceType` — never one of the resource KINDS, which is what a
/// call addressed AT a resource reports.
fn assert_reference_not_found(answer: &Answer, case: &str, member: &str, arn: &str) {
    assert_eq!(
        (answer.status, answer.error_type.as_str()),
        (404, "ResourceNotFoundException"),
        "case {case:?}: expected the modelled 404 for the unresolvable {member} {arn:?}, got {} \
         / {:?}",
        answer.status,
        answer.body
    );
    assert_eq!(
        answer.message(),
        expected_message(member, arn),
        "case {case:?}: expected the not-found sentence naming {member:?}, got {:?}",
        answer.message()
    );
    assert_eq!(
        (
            answer.body["ResourceId"].as_str(),
            answer.body["ResourceType"].as_str()
        ),
        (Some(arn), Some(member)),
        "case {case:?}: the refusal must carry the supplied ARN and the member that carried it, \
         got {:?}",
        answer.body
    );
    let resource_type = answer.text("ResourceType");
    assert!(
        !KINDS.contains(&resource_type.as_str()),
        "case {case:?}: a create reports the member its reference arrived in, not one of the \
         resource kinds {KINDS:?}, got {resource_type:?}"
    );
}

/// Assert a call ADDRESSED AT the connector `arn` reports the connector KIND, so the two
/// standpoints over one ARN are told apart.
async fn assert_read_reports_the_kind(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    arn: &str,
) {
    let read = harness::call(
        router,
        region,
        "GET",
        &format!("/connectors/{}", label(arn)),
        None,
    )
    .await;
    assert_eq!(
        (read.status, read.error_type.as_str()),
        (404, "ResourceNotFoundException"),
        "case {case:?}: expected the modelled 404 from GetConnector on {arn:?}, got {} / {:?}",
        read.status,
        read.body
    );
    assert_eq!(
        (
            read.body["ResourceType"].as_str(),
            read.message().to_string()
        ),
        (Some(KIND_CONNECTOR), expected_message(KIND_CONNECTOR, arn)),
        "case {case:?}: a read addressed at the connector reports its KIND, got {:?}",
        read.body
    );
}

/// `CreateConnector` handed a `CertificateAuthorityArn` Private CA holds nothing under names
/// that member — whether nothing was ever created under the ARN, other CAs are held beside it,
/// or the CA it names was created, served this very request, and was then permanently deleted
/// through Private CA's own front door.
#[tokio::test]
async fn create_connector_names_its_ca_member_however_the_reference_stopped_resolving() {
    // Rows differ along how the reference came to resolve to nothing, the Region the call is
    // signed for, and the CA id — never created, named beside a CA that IS held, and taken away
    // after it served the same request.
    for (case, region, taken_away, ca_id) in [
        (
            "a CA of this Region and account that was never created",
            REGION,
            false,
            "11111111-2222-3333-4444-555555555555",
        ),
        (
            "another CA id, in another Region",
            OTHER_REGION,
            false,
            "0123456f-89ab-cdef-0123-456789abcdef",
        ),
        (
            "a CA that served this same create and was then permanently deleted",
            REGION,
            true,
            "",
        ),
    ] {
        let (router, engine) = emulator_with_private_ca();

        // A CA Private CA DOES hold, in the status a create requires, and a connector created
        // from it: no refusal below is answered out of an empty store, on either service.
        let (held_ca, _certificate) =
            harness::active_private_ca(&router, &engine, region, "scep-ca-held").await;
        let live = active_connector(&router, &engine, region, case, &held_ca).await;
        let before = connector_count(&router, region, case).await;

        let arn = if taken_away {
            // The reference RESOLVED for this very request a moment ago: the create below is
            // the identical call, refused only because its CA is no longer there.
            let (doomed, _certificate) =
                harness::active_private_ca(&router, &engine, region, "scep-ca-doomed").await;
            let served = active_connector(&router, &engine, region, case, &doomed).await;
            assert_ne!(
                served, live,
                "case {case:?}: the CA that is about to be taken away must have served its own \
                 connector, got {served:?}"
            );
            harness::permanently_delete_private_ca(&router, &engine, region, &doomed).await;
            doomed
        } else {
            ca_arn(region, ca_id)
        };

        let refused = create_connector(
            &router,
            region,
            json!({ MEMBER_CERTIFICATE_AUTHORITY_ARN: arn }),
        )
        .await;
        assert_reference_not_found(&refused, case, MEMBER_CERTIFICATE_AUTHORITY_ARN, &arn);

        // The refusal admitted nothing: this Region holds exactly the connectors it held
        // before the refused call, the one the taken-away CA served included.
        let expected = if taken_away { before + 1 } else { before };
        assert_eq!(
            connector_count(&router, region, case).await,
            expected,
            "case {case:?}: the refused create must register no connector"
        );
        // And the CA the store does hold still serves the same request, so the refusal above
        // is about the reference and not about the operation.
        let admitted = create_connector(
            &router,
            region,
            json!({ MEMBER_CERTIFICATE_AUTHORITY_ARN: held_ca }),
        )
        .await;
        assert_eq!(
            (admitted.status, admitted.error_type.as_str()),
            (202, ""),
            "case {case:?}: a CA Private CA still holds must be admitted, got {} / {:?}",
            admitted.status,
            admitted.body
        );
    }
}

/// `CreateChallenge` handed a `ConnectorArn` this Region holds no connector under names that
/// member — whether nothing was ever created under the ARN, other connectors are held beside
/// it, or the connector it names minted a challenge for this very request and was then deleted
/// and torn down. The reads addressed at that same ARN keep the resource KIND.
#[tokio::test]
async fn create_challenge_names_its_connector_member_however_the_reference_stopped_resolving() {
    for (case, region, torn_down, connector_id) in [
        (
            "a connector of this Region that was never created",
            REGION,
            false,
            "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee",
        ),
        (
            "another connector id, in another Region",
            OTHER_REGION,
            false,
            "deadbeef-0000-1111-2222-333344445555",
        ),
        (
            "a connector that served this same create and was then torn down",
            REGION,
            true,
            "",
        ),
    ] {
        let (router, engine) = emulator_with_private_ca();

        // A connector this Region DOES hold, serving, so no refusal below is answered out of an
        // empty store.
        let (held_ca, _certificate) =
            harness::active_private_ca(&router, &engine, region, "scep-ca-challenge").await;
        let live = active_connector(&router, &engine, region, case, &held_ca).await;

        let arn = if torn_down {
            let doomed = active_connector(&router, &engine, region, case, &held_ca).await;
            // The reference RESOLVED for this very request a moment ago.
            let served = create_challenge(&router, region, &doomed).await;
            assert_eq!(
                (served.status, served.error_type.as_str()),
                (202, ""),
                "case {case:?}: the connector about to be torn down must serve the same create, \
                 got {} / {:?}",
                served.status,
                served.body
            );
            let accepted = harness::call(
                &router,
                region,
                "DELETE",
                &format!("/connectors/{}", label(&doomed)),
                None,
            )
            .await;
            assert_eq!(
                accepted.status, 202,
                "case {case:?}: expected 202 from DeleteConnector on {doomed:?}, got {} / {:?}",
                accepted.status, accepted.body
            );
            // The teardown is a transition the clock owes: made due, not waited for.
            harness::release_pending(&engine, &doomed);
            doomed
        } else {
            connector_arn(region, connector_id)
        };

        let refused = create_challenge(&router, region, &arn).await;
        assert_reference_not_found(&refused, case, MEMBER_CONNECTOR_ARN, &arn);

        // The same ARN, in the same store, handed to the call that IS addressed at that
        // connector: it reports the KIND where the create reported the member.
        assert_read_reports_the_kind(&router, region, case, &arn).await;
        assert_ne!(
            refused.body["ResourceType"],
            json!(KIND_CONNECTOR),
            "case {case:?}: the create must not report the kind the read reports, got {:?}",
            refused.body
        );

        // And the connector this Region does hold still serves the same request.
        let admitted = create_challenge(&router, region, &live).await;
        assert_eq!(
            (admitted.status, admitted.error_type.as_str()),
            (202, ""),
            "case {case:?}: a connector this Region holds must be admitted, got {} / {:?}",
            admitted.status,
            admitted.body
        );
    }
}
