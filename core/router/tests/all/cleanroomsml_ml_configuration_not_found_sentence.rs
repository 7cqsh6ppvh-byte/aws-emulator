// SPDX-License-Identifier: CC0-1.0

//! How Clean Rooms ML words the refusal of a membership it holds no ML configuration for.
//!
//! RULE: this service's `ResourceNotFoundException` states the KIND of resource the request
//! addressed and the identifier the request carried for it, in the SENTENCE that kind's own
//! control plane words the refusal with — so the ML configuration of a membership, a resource
//! addressed by the membership it belongs to rather than by an identifier of its own, is
//! refused `ML Configuration not found for membership ID: <membershipIdentifier>.`, with the
//! membership identifier from the request's URI label as its only variable part, while the
//! kinds addressed by an ARN of their own keep the sentence recorded for each of them.
//!
//! The rule holds for every way a membership comes to hold no configuration — never
//! configured, configured then released, an assignment that was refused, and an endpoint of
//! another region than the one an assignment was made through — and for both operations that
//! resolve one (`GetMLConfiguration`, `DeleteMLConfiguration`), which is what the rows of the
//! first table below differ along. The second table differs along the FORM of the identifier
//! filling the sentence's one variable slot, so the sentence is pinned as a template rather than
//! as one recorded message. The third differs along the kind addressed, so a wording belonging
//! to one kind cannot be answered for another.
//!
//! This suite lives here because a membership is a CLEAN ROOMS resource: every membership
//! below is created through Clean Rooms' own `CreateCollaboration` / `CreateMembership` on the
//! same engine that serves Clean Rooms ML, so an assignment that succeeds is an assignment
//! against what that service persisted.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// Percent-encoding one URI path segment the way an AWS SDK sends a non-greedy `@httpLabel`,
// from this test binary's one definition of it rather than a second copy.
use crate::cloudfront_key_value_store_handshake::segment as label;

/// The region the requests in this suite are signed for, unless a case signs for another.
const REGION: &str = "us-west-2";

/// A second endpoint, for the rows that address a resource through an endpoint other than the
/// one it was assigned or minted through.
const OTHER_REGION: &str = "eu-west-1";

/// The account every emulated resource belongs to.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// One emulator carrying Clean Rooms ML and the Clean Rooms that holds the memberships, over
/// ONE shared engine, exactly as the production router builds them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cleanroomsml_awsstarkcontrolservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_cleanrooms_awsbastioncontrolplaneservicelambda::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// What one call answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The wire error code (`__type`, possibly namespace-qualified), or the empty string on a
    /// success.
    fn error_code(&self) -> String {
        self.body
            .get("__type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .rsplit(['#', ':'])
            .next()
            .unwrap_or_default()
            .to_string()
    }

    /// The `message` of a failure body.
    fn message(&self) -> String {
        self.body
            .get("message")
            .or_else(|| self.body.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// One restJson1 call to `signing_name`'s endpoint in `region`. The SigV4 credential scope is
/// the routing key, so it is what sends a request to Clean Rooms ML or to Clean Rooms.
async fn call(
    router: &MultiServiceRouter,
    signing_name: &str,
    region: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let host = format!("{signing_name}.{region}.amazonaws.com");
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{uri}"))
        .header("host", host)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/{signing_name}/\
                 aws4_request, SignedHeaders=host, Signature=not-verified"
            ),
        );
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer { status, body }
}

/// A Clean Rooms ML ARN for `resource` in `region`, as every one of this service's ARN shapes
/// spells one (`^arn:aws[-a-z]*:cleanrooms-ml:[-a-z0-9]+:[0-9]{12}:...$`). Used to name
/// resources this emulator never minted.
fn ml_arn(region: &str, resource: &str) -> String {
    format!("arn:aws:cleanrooms-ml:{region}:{ACCOUNT}:{resource}")
}

/// A collaboration and a membership in it, both created through CLEAN ROOMS in `region`.
/// Answers the membership identifier.
async fn membership(router: &MultiServiceRouter, region: &str, name: &str) -> String {
    let created = call(
        router,
        "cleanrooms",
        region,
        "POST",
        "/collaborations",
        Some(json!({
            "name": name,
            "creatorDisplayName": "creator",
            "creatorMemberAbilities": ["CAN_QUERY"],
            "members": [],
            "queryLogStatus": "ENABLED",
        })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case {name:?}: CreateCollaboration must persist a collaboration, got {}: {:?}",
        created.status, created.body
    );
    let collaboration = created.body["collaboration"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: CreateCollaboration answered {:?}", created.body))
        .to_string();

    let joined = call(
        router,
        "cleanrooms",
        region,
        "POST",
        "/memberships",
        Some(json!({
            "collaborationIdentifier": collaboration,
            "queryLogStatus": "ENABLED",
        })),
    )
    .await;
    assert_eq!(
        joined.status, 200,
        "case {name:?}: CreateMembership must persist a membership, got {}: {:?}",
        joined.status, joined.body
    );
    joined.body["membership"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: CreateMembership answered {:?}", joined.body))
        .to_string()
}

async fn put_configuration(
    router: &MultiServiceRouter,
    region: &str,
    membership: &str,
    s3_uri: &str,
) -> Answer {
    call(
        router,
        "cleanrooms-ml",
        region,
        "PUT",
        &format!("/memberships/{membership}/ml-configurations"),
        Some(json!({
            "defaultOutputLocation": {
                // `MLOutputConfiguration$roleArn` is required and matches `IamRoleArn`'s
                // `^arn:aws[-a-z]*:iam::[0-9]{12}:role/.+$`; a role this account's IAM holds
                // nothing under establishes nothing about the destination, so the assignment
                // stands.
                "roleArn": format!("arn:aws:iam::{ACCOUNT}:role/CleanRoomsMLRole"),
                "destination": { "s3Destination": { "s3Uri": s3_uri } },
            }
        })),
    )
    .await
}

async fn get_configuration(router: &MultiServiceRouter, region: &str, membership: &str) -> Answer {
    call(
        router,
        "cleanrooms-ml",
        region,
        "GET",
        &format!("/memberships/{membership}/ml-configurations"),
        None,
    )
    .await
}

async fn delete_configuration(
    router: &MultiServiceRouter,
    region: &str,
    membership: &str,
) -> Answer {
    call(
        router,
        "cleanrooms-ml",
        region,
        "DELETE",
        &format!("/memberships/{membership}/ml-configurations"),
        None,
    )
    .await
}

/// The whole sentence a membership holding no ML configuration is refused with, spelled out
/// here rather than read from the service, so a changed template fails this suite. The fixed
/// text is `ML Configuration not found for membership ID: ` and the trailing `.`; the
/// membership identifier the request carried is the only variable part.
fn expected_refusal(membership: &str) -> String {
    format!("ML Configuration not found for membership ID: {membership}.")
}

/// Every way a membership comes to hold no ML configuration is refused, by both operations
/// that resolve one, with the sentence that names the identifier as a membership id.
#[tokio::test]
async fn a_membership_holding_no_ml_configuration_is_refused_by_its_membership_id() {
    let router = emulator();

    // A `UUID` (`@length(36, 36)`, `^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$`)
    // no `CreateMembership` ever answered.
    let never_created = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee".to_string();

    let never_configured = membership(&router, REGION, "crml-never-configured").await;

    let released = membership(&router, REGION, "crml-released").await;
    let assigned = put_configuration(&router, REGION, &released, "s3://ml-output/released/").await;
    assert_eq!(
        assigned.status, 200,
        "the fixture assignment must answer HTTP 200, got {}: {:?}",
        assigned.status, assigned.body
    );
    let released_again = delete_configuration(&router, REGION, &released).await;
    assert_eq!(
        released_again.status, 200,
        "the fixture release must answer HTTP 200, got {}: {:?}",
        released_again.status, released_again.body
    );

    // A membership another region's endpoint holds is nothing THIS endpoint can configure, so
    // the assignment below is refused and persists nothing — the read after it is a read for a
    // membership whose only assignment was refused.
    let refused_assignment = membership(&router, OTHER_REGION, "crml-refused-assignment").await;
    let refused =
        put_configuration(&router, REGION, &refused_assignment, "s3://ml-output/refused/").await;
    // `PutMLConfiguration` models no not-found error, so the refusal is the modelled
    // `ValidationException` (HTTP 400).
    assert_eq!(
        (refused.status, refused.error_code().as_str()),
        (400, "ValidationException"),
        "an assignment for a membership this endpoint does not hold must be refused as invalid, \
         got {}: {:?}",
        refused.status,
        refused.body
    );

    let assigned_elsewhere = membership(&router, REGION, "crml-other-endpoint").await;
    let standing = put_configuration(
        &router,
        REGION,
        &assigned_elsewhere,
        "s3://ml-output/standing/",
    )
    .await;
    assert_eq!(
        standing.status, 200,
        "the fixture assignment must answer HTTP 200, got {}: {:?}",
        standing.status, standing.body
    );

    for (case, region, membership) in [
        (
            "a membership identifier no collaboration ever answered",
            REGION,
            never_created,
        ),
        (
            "a membership that was never configured",
            REGION,
            never_configured,
        ),
        (
            "a configuration that was assigned and then released",
            REGION,
            released.clone(),
        ),
        (
            "a membership whose only assignment was refused",
            REGION,
            refused_assignment,
        ),
        (
            "another endpoint than the one the configuration was assigned through",
            OTHER_REGION,
            assigned_elsewhere.clone(),
        ),
    ] {
        let expected = expected_refusal(&membership);
        for (operation, answer) in [
            (
                "GetMLConfiguration",
                get_configuration(&router, region, &membership).await,
            ),
            (
                "DeleteMLConfiguration",
                delete_configuration(&router, region, &membership).await,
            ),
        ] {
            assert_eq!(
                (answer.status, answer.error_code().as_str()),
                (404, "ResourceNotFoundException"),
                "case {case:?} / {operation}: expected HTTP 404 ResourceNotFoundException, got \
                 {}: {:?}",
                answer.status,
                answer.body
            );
            assert_eq!(
                answer.message(),
                expected,
                "case {case:?} / {operation}: expected {expected:?}, got {:?}",
                answer.message()
            );
        }
    }

    // None of the refusals above released anything: the endpoint the standing configuration was
    // assigned through still serves it, and a second release of the one that WAS released is
    // still refused with the same sentence.
    let still_there = get_configuration(&router, REGION, &assigned_elsewhere).await;
    assert_eq!(
        still_there.status, 200,
        "the endpoint the configuration was assigned through must still serve it, got {}: {:?}",
        still_there.status, still_there.body
    );
    let repeat = delete_configuration(&router, REGION, &released).await;
    let expected = expected_refusal(&released);
    assert_eq!(
        (repeat.status, repeat.error_code().as_str()),
        (404, "ResourceNotFoundException"),
        "a repeated release has nothing to release, got {}: {:?}",
        repeat.status,
        repeat.body
    );
    assert_eq!(
        repeat.message(),
        expected,
        "a repeated release must answer {expected:?}, got {:?}",
        repeat.message()
    );
}

/// The sentence is a TEMPLATE: its only variable part is the membership identifier the request
/// carried in its URI label, so the refusal states that label back whatever identifier the model
/// admits, and never an identifier of a configuration the endpoint happens to hold.
///
/// The rows differ along the FORM of the identifier filling the slot — each published bound of
/// the alphabet `UUID`'s pattern admits, digits only, letters only and a mixed value — and along
/// the endpoint the request reaches, which the sentence does not name. One membership is
/// configured throughout, so each row is a miss on a store that holds a record rather than on an
/// empty one.
#[tokio::test]
async fn the_refusal_states_the_membership_identifier_the_request_carried() {
    let router = emulator();

    let configured = membership(&router, REGION, "crml-identifier-slot").await;
    let assigned = put_configuration(&router, REGION, &configured, "s3://ml-output/slot/").await;
    assert_eq!(
        assigned.status, 200,
        "the fixture assignment must answer HTTP 200, got {}: {:?}",
        assigned.status, assigned.body
    );

    // Every row is a `UUID` as that shape declares one (`@length(36, 36)`,
    // `^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$`), and none of them is a
    // membership any `CreateMembership` answered.
    for (case, identifier) in [
        (
            "the lowest value the pattern admits",
            "00000000-0000-0000-0000-000000000000",
        ),
        (
            "the highest value the pattern admits",
            "ffffffff-ffff-ffff-ffff-ffffffffffff",
        ),
        ("digits only", "12345678-9012-3456-7890-123456789012"),
        ("letters only", "abcdefab-cdef-abcd-efab-cdefabcdefab"),
        ("a mixed value", "3f2504e0-4f89-41d3-9a0c-0305e82c3301"),
    ] {
        let expected = expected_refusal(identifier);
        for region in [REGION, OTHER_REGION] {
            for (operation, answer) in [
                (
                    "GetMLConfiguration",
                    get_configuration(&router, region, identifier).await,
                ),
                (
                    "DeleteMLConfiguration",
                    delete_configuration(&router, region, identifier).await,
                ),
            ] {
                assert_eq!(
                    (answer.status, answer.error_code().as_str()),
                    (404, "ResourceNotFoundException"),
                    "case {case:?} / {operation} at {region}: expected HTTP 404 \
                     ResourceNotFoundException, got {}: {:?}",
                    answer.status,
                    answer.body
                );
                assert_eq!(
                    answer.message(),
                    expected,
                    "case {case:?} / {operation} at {region}: expected {expected:?}, got {:?}",
                    answer.message()
                );
            }
        }
    }

    // The one configuration the store holds was named by none of those refusals and released by
    // none of them: it is still served. What the sentence is after a release is the first suite's
    // case, not repeated here.
    let still_there = get_configuration(&router, REGION, &configured).await;
    assert_eq!(
        still_there.status, 200,
        "the configured membership must still be served, got {}: {:?}",
        still_there.status, still_there.body
    );
}

/// The sentence belongs to the KIND addressed: the ML configuration of a membership names the
/// identifier as a membership id, while the kinds addressed by an ARN of their own keep the
/// sentence recorded for each of them, so no kind inherits another's wording.
#[tokio::test]
async fn each_kind_keeps_the_sentence_recorded_for_it() {
    let router = emulator();
    let unconfigured = membership(&router, REGION, "crml-kind-wording").await;
    let algorithm = ml_arn(
        REGION,
        "configured-model-algorithm/9c6b1a0e-4d2f-4a11-8e77-5b0c3d9f1a2b",
    );
    let dataset = ml_arn(
        REGION,
        "training-dataset/5f1c7d3a-9b84-4f62-ae30-6c21d7e8b905",
    );
    let model = ml_arn(
        REGION,
        "audience-model/7d2e4c8b-13af-4d59-9c62-0fa8b4e7d316",
    );

    for (case, method, uri, expected) in [
        (
            "the ML configuration of a membership, read",
            "GET",
            format!("/memberships/{unconfigured}/ml-configurations"),
            expected_refusal(&unconfigured),
        ),
        (
            "the ML configuration of a membership, deleted",
            "DELETE",
            format!("/memberships/{unconfigured}/ml-configurations"),
            expected_refusal(&unconfigured),
        ),
        (
            "a configured model algorithm read by its ARN",
            "GET",
            format!("/configured-model-algorithms/{}", label(&algorithm)),
            format!("Configured Model Algorithm: {algorithm} not found."),
        ),
        (
            "a training dataset read by its ARN",
            "GET",
            format!("/training-dataset/{}", label(&dataset)),
            format!("Training Dataset {dataset} does not exist."),
        ),
        (
            "an audience model read by its ARN",
            "GET",
            format!("/audience-model/{}", label(&model)),
            format!("Audience Model {model} does not exist."),
        ),
    ] {
        let answer = call(&router, "cleanrooms-ml", REGION, method, &uri, None).await;
        assert_eq!(
            (answer.status, answer.error_code().as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected HTTP 404 ResourceNotFoundException from {method} {uri}, got \
             {}: {:?}",
            answer.status,
            answer.body
        );
        assert_eq!(
            answer.message(),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            answer.message()
        );
    }
}
