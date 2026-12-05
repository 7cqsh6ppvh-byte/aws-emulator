// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHICH identifier a call addressed at a method's integration
//! reports as unresolvable.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees, not what a handler returns. The emulator, the request builder, the
//! `CreateRestApi`/`CreateResource`/`PutMethod`/`PutIntegration` helpers and the refusal
//! assertion are this crate's existing harness, reused from `rest_api_lifecycle`,
//! `method_integration` and `base_path_mapping`.
//!
//! The RULE under test: a `NotFoundException` names the identifier of the request that
//! RESOLVED TO NOTHING, and the verb in the URI of an integration-addressed call is one
//! of them — so a verb the resource holds no method under is refused as an unresolvable
//! METHOD identifier ("Invalid Method identifier specified"), whichever record under that
//! method the call was after, while the integration wording ("Invalid Integration
//! identifier specified") answers a method that EXISTS and carries no integration. The
//! two conditions are therefore distinguishable from the message alone: the first means
//! the method was never created, the second means `PutIntegration` has not been called.
//!
//! The rows span every operation whose URI carries the verb below the integration — the
//! integration's own read, patch and delete, and all four calls on an integration
//! RESPONSE — rather than the one recorded call, and each is sent against both conditions.
//! The sibling `integration_address_resolution` suite tables the rest of that address: the
//! status code a response is keyed by, the resource half, and what the delete does with a
//! method that carries no integration.

use serde_json::{json, Value};

use crate::base_path_mapping::assert_refusal;
use crate::method_integration::{put_integration, resource_with_a_method};
use crate::rest_api_lifecycle::{create_api, Gateway};

/// The sentence an unresolvable METHOD identifier earns, written out here rather than
/// imported from the crate so a change of wording is caught rather than followed. Source:
/// API Gateway's recorded refusal of a `GetIntegration` whose verb names no method of the
/// addressed resource.
const NO_SUCH_METHOD: &str = "Invalid Method identifier specified";

/// The sentence a method that exists and carries no integration earns; see
/// [`NO_SUCH_METHOD`].
const NO_SUCH_INTEGRATION: &str = "Invalid Integration identifier specified";

/// The modelled failure both conditions are answered with.
const NOT_FOUND: (u16, &str) = (404, "NotFoundException");

/// One row: the operation, its HTTP method, the part of the URI below the method's verb,
/// and the request body it carries.
type AddressedCall<'a> = (&'a str, &'a str, &'a str, Option<Value>);

/// Every call whose URI addresses a record at or below a method's integration.
fn integration_addressed_calls() -> Vec<AddressedCall<'static>> {
    vec![
        ("GetIntegration", "GET", "/integration", None),
        (
            "UpdateIntegration",
            "PATCH",
            "/integration",
            Some(json!({ "patchOperations": [] })),
        ),
        ("DeleteIntegration", "DELETE", "/integration", None),
        (
            "GetIntegrationResponse",
            "GET",
            "/integration/responses/200",
            None,
        ),
        (
            "PutIntegrationResponse",
            "PUT",
            "/integration/responses/200",
            Some(json!({})),
        ),
        (
            "UpdateIntegrationResponse",
            "PATCH",
            "/integration/responses/200",
            Some(json!({ "patchOperations": [] })),
        ),
        (
            "DeleteIntegrationResponse",
            "DELETE",
            "/integration/responses/200",
            None,
        ),
    ]
}

#[tokio::test]
async fn a_verb_the_resource_holds_no_method_under_is_refused_as_an_unresolvable_method() {
    let gateway = Gateway::new();
    let (api, root) = create_api(&gateway, "integration-address-no-method").await;
    // The resource carries a GET method, so the rows address a verb of the catalog that
    // was never put on it: the resource resolves and the METHOD does not.
    let resource =
        resource_with_a_method(&gateway, &api, &root, "pets", "GET", json!({})).await;
    let created = put_integration(&gateway, &api, &resource, "GET", json!({ "type": "MOCK" })).await;
    assert_eq!(
        created.status, 201,
        "case PutIntegration(GET): expected 201, got {} with {:?}",
        created.status, created.body
    );

    // Rows also differ in the unresolvable verb, so the refusal is shown to be the
    // identifier's and not one verb's.
    for verb in ["POST", "DELETE", "ANY"] {
        for (operation, method, suffix, body) in integration_addressed_calls() {
            let case = format!("{operation} on the {verb} method, which was never created");
            let answer = gateway
                .call(
                    method,
                    &format!("/restapis/{api}/resources/{resource}/methods/{verb}{suffix}"),
                    body,
                )
                .await;
            assert_refusal(&answer, NOT_FOUND, NO_SUCH_METHOD, &case);
        }

        // The call that CREATES the integration reports the same unresolvable method: the
        // record it has to find to attach one to is the method.
        let case = format!("PutIntegration on the {verb} method, which was never created");
        let answer = put_integration(&gateway, &api, &resource, verb, json!({ "type": "MOCK" })).await;
        assert_refusal(&answer, NOT_FOUND, NO_SUCH_METHOD, &case);
    }
}

#[tokio::test]
async fn a_method_that_carries_no_integration_is_refused_as_an_unresolvable_integration() {
    let gateway = Gateway::new();
    let (api, root) = create_api(&gateway, "integration-address-no-integration").await;

    // Rows differ in the verb the method was created under, and each gets its own
    // resource so no row's expectation rests on another's integration.
    for verb in ["GET", "POST", "ANY"] {
        let resource = resource_with_a_method(
            &gateway,
            &api,
            &root,
            &format!("pets-{verb}"),
            verb,
            json!({}),
        )
        .await;
        for (operation, method, suffix, body) in integration_addressed_calls() {
            let case = format!("{operation} on the {verb} method, which carries no integration");
            let answer = gateway
                .call(
                    method,
                    &format!("/restapis/{api}/resources/{resource}/methods/{verb}{suffix}"),
                    body,
                )
                .await;
            if operation == "DeleteIntegration" {
                // The integration is the ONE record that slot of the method holds, so a
                // method that already carries none is in the state this call asks for.
                assert_eq!(
                    answer.status, 204,
                    "case {case}: expected the modelled 204, got {} with {:?}",
                    answer.status, answer.body
                );
                continue;
            }
            assert_refusal(&answer, NOT_FOUND, NO_SUCH_INTEGRATION, &case);
        }

        // And the call that creates the integration is served: the method it attaches one
        // to is exactly the record the rows above resolved.
        let created =
            put_integration(&gateway, &api, &resource, verb, json!({ "type": "MOCK" })).await;
        assert_eq!(
            created.status, 201,
            "case PutIntegration({verb}): expected 201 on a method with no integration, got {} with {:?}",
            created.status, created.body
        );
    }
}

#[tokio::test]
async fn the_two_conditions_are_told_apart_by_their_messages() {
    let gateway = Gateway::new();
    let (api, root) = create_api(&gateway, "integration-address-contrast").await;
    let resource =
        resource_with_a_method(&gateway, &api, &root, "pets", "GET", json!({})).await;

    let absent_method = gateway
        .call(
            "GET",
            &format!("/restapis/{api}/resources/{resource}/methods/POST/integration"),
            None,
        )
        .await;
    let no_integration = gateway
        .call(
            "GET",
            &format!("/restapis/{api}/resources/{resource}/methods/GET/integration"),
            None,
        )
        .await;

    assert_refusal(
        &absent_method,
        NOT_FOUND,
        NO_SUCH_METHOD,
        "GetIntegration on a method that does not exist",
    );
    assert_refusal(
        &no_integration,
        NOT_FOUND,
        NO_SUCH_INTEGRATION,
        "GetIntegration on a method with no integration",
    );
    assert_ne!(
        absent_method.body["message"], no_integration.body["message"],
        "case the two conditions: expected distinguishable messages, got {:?} for both",
        absent_method.body["message"]
    );
}
