// SPDX-License-Identifier: CC0-1.0

//! WHICH identifier a `ResourceNotFoundException` names, end to end over HTTP.
//!
//! RULE: a refusal naming a resource that is not there names the resource's OWN identifier —
//! the minted field of its ARN's resource segment, everything after the last `:` — and never
//! the type-qualified path around it. A service's resource segment is
//! `service/<name>:<minted id>`, so what the refusal names is that minted id alone, while a
//! segment carrying no minted field (an ARN a caller spelled itself) is its own identifier.
//! The same value is reported in `ResourceNotFoundException$resourceId`, and every reader of
//! the resource words it the same way.
//!
//! The suites are TABLES over what the rule generalises over: the NAME the service was
//! created under (so the segment the minted id trails varies in length and character class),
//! the READER that resolves the dead ARN, and the FORM of the resource segment (minted, or
//! spelled by the caller with no minted field at all). A system is the control: it carries an
//! identifier of its own (`System$systemId`), so a refusal naming one names that id.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_resiliencehubv2_ngrhservicecore::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The modelled routes these suites drive.
const CREATE_SERVICE: &str = "/v2/create-service";
const DELETE_SERVICE: &str = "/v2/delete-service";
const GET_SERVICE: &str = "/v2/get-service";
const LIST_SERVICE_FUNCTIONS: &str = "/v2/list-functions";
const LIST_ASSERTIONS: &str = "/v2/list-assertions";
const CREATE_SYSTEM: &str = "/v2/create-system";
const DELETE_SYSTEM: &str = "/v2/delete-system";
const GET_SYSTEM: &str = "/v2/get-system";

/// The Region these suites sign for, and the account every emulated ARN carries.
const REGION: &str = "us-west-2";
const ACCOUNT: &str = "000000000000";

/// A SigV4 `Authorization` header naming this service's signing name. Signature verification
/// is off for these tests, so the value only has to parse.
const SIGNED: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDTESTONLY00000000/20260101/us-west-2/resiliencehub/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0123456789abcdef";

fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

async fn call(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body
        .map(|value| serde_json::to_vec(&value).expect("a JSON body serializes"))
        .unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", SIGNED)
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let raw = response.into_body();
    let parsed = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The modelled error code of a refusal, from the restJson1 `__type` discriminator.
fn error_code(body: &Value) -> String {
    body["__type"]
        .as_str()
        .unwrap_or("<no __type>")
        .rsplit(['#', ':'])
        .next()
        .unwrap_or("<no __type>")
        .to_string()
}

/// The identifier the rule says a refusal for `arn` names: the minted field of the resource
/// segment, everything after the LAST `:`.
fn minted_identifier(arn: &str) -> &str {
    arn.rsplit(':').next().unwrap_or(arn)
}

/// Create a service named `name` and answer its minted ARN.
async fn create_service(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, body) = call(
        router,
        "POST",
        CREATE_SERVICE,
        Some(json!({
            "name": name,
            "regions": [REGION],
            "permissionModel": {"invokerRoleName": "ResilienceHubRole"},
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: creating {name} expected 200, got {status} {body:?}"
    );
    body["service"]["serviceArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no service.serviceArn in {body:?}"))
        .to_string()
}

/// Delete the service `arn` names.
async fn delete_service(router: &MultiServiceRouter, case: &str, arn: &str) {
    let (status, body) = call(
        router,
        "POST",
        DELETE_SERVICE,
        Some(json!({"serviceArn": arn})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: deleting {arn} expected 200, got {status} {body:?}"
    );
}

/// Assert `body` is the not-found refusal for a resource of `resource_type` whose own
/// identifier is `identifier`: the 404, the modelled code, the `resourceId` member and the
/// one sentence they are worded with.
fn assert_names(case: &str, resource_type: &str, identifier: &str, status: u16, body: &Value) {
    assert_eq!(
        status, 404,
        "case {case:?}: expected HTTP 404, got {status} {body:?}"
    );
    assert_eq!(
        error_code(body),
        "ResourceNotFoundException",
        "case {case:?}: expected ResourceNotFoundException, got {body:?}"
    );
    assert_eq!(
        body["resourceId"].as_str(),
        Some(identifier),
        "case {case:?}: expected resourceId {identifier:?}, got {:?}",
        body["resourceId"]
    );
    let expected = format!("{resource_type} not found: {identifier}");
    assert_eq!(
        body["message"].as_str(),
        Some(expected.as_str()),
        "case {case:?}: expected message {expected:?}, got {:?}",
        body["message"]
    );
}

/// RULE over the class of names `EntityName` admits (`@length 2..60`, `@pattern
/// ^[A-Za-z0-9][A-Za-z0-9_\-]{1,59}$`, from `smithy_query(query="shape",
/// shape="EntityName")`): whatever name the segment carries, the refusal names the minted id
/// alone — never the `service/` qualifier, never the name beside it.
#[tokio::test]
async fn a_refusal_names_the_minted_identifier_of_a_deleted_service() {
    let sixty_character_name = "n".repeat(60);
    let names = [
        ("the 2-character lower bound", "ab".to_string()),
        ("the 60-character upper bound", sixty_character_name),
        ("a name starting with a digit", "9lives-svc".to_string()),
        ("a name carrying an underscore", "Check_Out_1".to_string()),
        ("a name spelling the resource token", "service".to_string()),
    ];

    for (case, name) in names {
        let router = emulator();
        let arn = create_service(&router, case, &name).await;
        let identifier = minted_identifier(&arn).to_string();
        // The minted field is the id and nothing else: the type token and the name stay out
        // of it. Asserted on the SEGMENT the ARN carries — `service/<name>:<minted id>`, so
        // the qualifier and the name both sit BEFORE the field the refusal names — rather
        // than by looking for the name inside the id: a minted id is six characters drawn
        // from an alphabet of thirty-six (`state::MINTED_ID_LEN`), whose letters can spell a
        // two-character name by chance, which is a coincidence and not the defect this rule
        // guards against.
        let segment = format!("service/{name}:{identifier}");
        assert!(
            arn.ends_with(&segment)
                && !identifier.is_empty()
                && !identifier.contains('/')
                && identifier != name,
            "case {case:?}: expected the minted field of {arn:?} to be the id alone, got \
             {identifier:?}"
        );

        delete_service(&router, case, &arn).await;

        let (status, body) = call(
            &router,
            "GET",
            &format!("{GET_SERVICE}?serviceArn={arn}"),
            None,
        )
        .await;
        assert_names(case, "Service", &identifier, status, &body);
    }
}

/// RULE applied over every reader that resolves a `serviceArn`: each refuses the dead ARN
/// with the same sentence around the same identifier, so one missing service is worded one
/// way however it is reached.
#[tokio::test]
async fn every_reader_of_a_dead_service_names_the_same_identifier() {
    let router = emulator();
    let arn = create_service(&router, "the shared wording", "SharedWording").await;
    let identifier = minted_identifier(&arn).to_string();
    delete_service(&router, "the shared wording", &arn).await;

    let readers = [
        ("GetService", format!("{GET_SERVICE}?serviceArn={arn}")),
        (
            "ListServiceFunctions",
            format!("{LIST_SERVICE_FUNCTIONS}?serviceArn={arn}"),
        ),
        (
            "ListAssertions",
            format!("{LIST_ASSERTIONS}?serviceArn={arn}"),
        ),
    ];
    for (reader, uri) in readers {
        let (status, body) = call(&router, "GET", &uri, None).await;
        assert_names(reader, "Service", &identifier, status, &body);
    }
}

/// RULE at the other end of the class: a resource segment the CALLER spelled carries no
/// minted field, so the whole segment is the identifier it holds. The rows span the forms
/// such a segment takes — a UUID, a bare name, a path-shaped id — beside one segment that
/// DOES carry a minted field, which names that field alone.
#[tokio::test]
async fn a_segment_without_a_minted_field_is_its_own_identifier() {
    let router = emulator();
    let rows = [
        (
            "a UUID the caller spelled",
            "service/00000000-0000-4000-8000-000000000000",
            "service/00000000-0000-4000-8000-000000000000",
        ),
        ("a bare name", "service/absent", "service/absent"),
        (
            "a path-shaped segment",
            "service/team/absent",
            "service/team/absent",
        ),
        (
            "a segment carrying a minted field",
            "service/Absent:ffffff",
            "ffffff",
        ),
    ];
    for (case, segment, identifier) in rows {
        let arn = format!("arn:aws:resiliencehub:{REGION}:{ACCOUNT}:{segment}");
        let (status, body) = call(
            &router,
            "GET",
            &format!("{GET_SERVICE}?serviceArn={arn}"),
            None,
        )
        .await;
        assert_names(case, "Service", identifier, status, &body);
    }
}

/// The CONTROL: a system carries an identifier of its own — `System$systemId`, the id its ARN
/// holds after the `system/` qualifier and the id every reader of a system reports — so a
/// refusal naming one names that id.
#[tokio::test]
async fn a_refusal_naming_a_system_names_the_system_id_it_reports() {
    let router = emulator();
    let (status, body) = call(
        &router,
        "POST",
        CREATE_SYSTEM,
        Some(json!({"name": "SystemControl"})),
    )
    .await;
    assert_eq!(
        status, 200,
        "creating the system expected 200, got {status} {body:?}"
    );
    let system_arn = body["system"]["systemArn"]
        .as_str()
        .unwrap_or_else(|| panic!("no system.systemArn in {body:?}"))
        .to_string();
    let system_id = body["system"]["systemId"]
        .as_str()
        .unwrap_or_else(|| panic!("no system.systemId in {body:?}"))
        .to_string();

    let (status, body) = call(
        &router,
        "POST",
        DELETE_SYSTEM,
        Some(json!({"systemArn": system_arn})),
    )
    .await;
    assert_eq!(
        status, 200,
        "deleting the system expected 200, got {status} {body:?}"
    );

    let (status, body) = call(
        &router,
        "GET",
        &format!("{GET_SYSTEM}?systemArn={system_arn}"),
        None,
    )
    .await;
    assert_names("a deleted system", "System", &system_id, status, &body);
}
