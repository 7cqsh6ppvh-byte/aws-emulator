// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SIZE of one MAPPING TEMPLATE the control plane saves: how long a
//! `requestTemplates` or `responseTemplates` value may be, and what the refusal of one past
//! that states.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client sees,
//! not what a handler returns. The emulator and the `CreateRestApi`/`PutMethod`/
//! `PutIntegration`/`PutIntegrationResponse` helpers are this crate's existing harness.
//!
//! THE RULE UNDER TEST, one level above the recorded case (one template, one length):
//!
//! > A mapping template is "a map of Velocity templates" keyed by content type
//! > (`Integration$requestTemplates`, `IntegrationResponse$responseTemplates`) and API Gateway
//! > publishes ONE quota for a single template: 300 KB. A template up to that size is saved
//! > and read back byte for byte by the `Get*` of the resource it was saved on; a template
//! > past it is a resource too large to save — `BadRequestException` carrying API Gateway's own
//! > fixed sentence, with no value of the request in it — and the resource keeps the templates
//! > it already had.
//!
//! The rows span what the rule generalises over: the template's SIZE (a realistic one far
//! under the quota, a third of it, one byte short of the quota, exactly at it, one byte past
//! it, twice it) and the OPERATION that saves it — `PutIntegration` and the patch of its
//! `requestTemplates`, `PutIntegrationResponse` and the patch of its `responseTemplates` —
//! because one quota cannot differ by the call that writes the template.

use serde_json::{json, Value};

use service_com_amazonaws_apigateway_backplanecontrolservice::ops::put_integration::{
    MAX_TEMPLATE_BYTES, TEMPLATE_TOO_LARGE,
};

use crate::integration_response::{
    get_integration_response, put_integration_response, resource_with_an_integration,
};
use crate::method_integration::{get_integration, put_integration};
use crate::rest_api_lifecycle::{assert_failure, create_api, Answer, Gateway};

/// The verb each row's method is written on.
const VERB: &str = "GET";

/// The content type each row's template is keyed by: "the key is an Accept/Content-Type header
/// value" (`Integration$requestTemplates`).
const CONTENT_TYPE: &str = "application/json";

/// [`CONTENT_TYPE`] as a patch path's reference token spells it, with its `/` escaped as
/// `~1` the way `PatchOperation$path` requires of a name carrying the pointer separator.
const CONTENT_TYPE_TOKEN: &str = "application~1json";

/// The status code the integration response each row writes is keyed by.
const STATUS_CODE: &str = "200";

/// The error shape a refused save carries.
const BAD_REQUEST: &str = "BadRequestException";

/// The template every row's resource carries BEFORE the row's own save, which a refused save
/// has to leave in place.
const PREVIOUS_TEMPLATE: &str = r#"{"previous": "$input.body"}"#;

/// A Velocity template of exactly `bytes` bytes: a document naming the request's body,
/// followed by a `##` comment whose text pads it out — a comment "renders as nothing", so the
/// padding changes the template's size and not what it renders.
fn template_of(bytes: usize) -> String {
    let mut template = String::with_capacity(bytes);
    template.push_str(r#"{"body": $input.json('$')}##"#);
    while template.len() < bytes {
        template.push('t');
    }
    assert_eq!(
        template.len(),
        bytes,
        "a template of {bytes} bytes must measure {bytes}"
    );
    template
}

/// One row: what it is called, how large its template is, and whether that template is saved.
struct Row {
    case: &'static str,
    bytes: usize,
    saved: bool,
}

/// The sizes the rule generalises over, each as a row. A realistic mapping template is a few
/// hundred bytes; the rest sit around the published quota, which is where the service stops.
const ROWS: &[Row] = &[
    Row {
        case: "a realistic template",
        bytes: 512,
        saved: true,
    },
    Row {
        case: "a template a third of the quota",
        bytes: MAX_TEMPLATE_BYTES / 3,
        saved: true,
    },
    Row {
        case: "a template one byte short of the quota",
        bytes: MAX_TEMPLATE_BYTES - 1,
        saved: true,
    },
    Row {
        case: "a template exactly at the quota",
        bytes: MAX_TEMPLATE_BYTES,
        saved: true,
    },
    Row {
        case: "a template one byte past the quota",
        bytes: MAX_TEMPLATE_BYTES + 1,
        saved: false,
    },
    Row {
        case: "a template at twice the quota",
        bytes: MAX_TEMPLATE_BYTES * 2,
        saved: false,
    },
];

/// Assert one save: a template the quota admits is saved and `stored` reads it back byte for
/// byte, and one past the quota is refused with API Gateway's fixed sentence, leaving
/// [`PREVIOUS_TEMPLATE`] stored.
fn assert_saved(answer: &Answer, stored: &Value, row: &Row, template: &str, case: &str) {
    if row.saved {
        assert!(
            answer.status == 200 || answer.status == 201,
            "case {case}: expected the template of {} bytes to be saved, got {} with {:?}",
            row.bytes,
            answer.status,
            answer.body
        );
        assert_eq!(
            stored,
            &json!(template),
            "case {case}: expected the saved template read back byte for byte, got {} bytes",
            stored.as_str().unwrap_or_default().len()
        );
        return;
    }
    assert_failure(answer, 400, BAD_REQUEST, case);
    let message = answer.body["message"].as_str().unwrap_or_default();
    assert_eq!(
        message, TEMPLATE_TOO_LARGE,
        "case {case}: expected the refusal {TEMPLATE_TOO_LARGE:?}, got {message:?}"
    );
    assert_eq!(
        stored,
        &json!(PREVIOUS_TEMPLATE),
        "case {case}: a refused save must leave the previous template in place, got {stored:?}"
    );
}

#[tokio::test]
async fn an_integrations_request_template_is_saved_up_to_the_published_quota() {
    for (index, row) in ROWS.iter().enumerate() {
        let template = template_of(row.bytes);
        // The two calls that WRITE the member: the put that replaces the whole integration
        // and the patch that writes the one entry. One emulator per row and per call, so
        // what one row saved cannot decide the next row's answer.
        for patched in [false, true] {
            let gateway = Gateway::new();
            let (api, root) = create_api(&gateway, &format!("request-template-{index}")).await;
            let resource =
                resource_with_an_integration(&gateway, &api, &root, "pets", VERB).await;
            let seeded = put_integration(
                &gateway,
                &api,
                &resource,
                VERB,
                json!({ "type": "MOCK", "requestTemplates": { CONTENT_TYPE: PREVIOUS_TEMPLATE } }),
            )
            .await;
            assert_eq!(
                seeded.status, 201,
                "case {}: expected the integration to take the template it starts with, got \
                 {} with {:?}",
                row.case, seeded.status, seeded.body
            );
            let (written, answer) = if patched {
                (
                    "UpdateIntegration",
                    gateway
                        .call(
                            "PATCH",
                            &format!(
                                "/restapis/{api}/resources/{resource}/methods/{VERB}/integration"
                            ),
                            Some(json!({
                                "patchOperations": [{
                                    "op": "replace",
                                    "path": format!("/requestTemplates/{CONTENT_TYPE_TOKEN}"),
                                    "value": template,
                                }],
                            })),
                        )
                        .await,
                )
            } else {
                (
                    "PutIntegration",
                    put_integration(
                        &gateway,
                        &api,
                        &resource,
                        VERB,
                        json!({
                            "type": "MOCK",
                            "requestTemplates": { CONTENT_TYPE: template },
                        }),
                    )
                    .await,
                )
            };
            let read = get_integration(&gateway, &api, &resource, VERB).await;
            assert_saved(
                &answer,
                &read.body["requestTemplates"][CONTENT_TYPE],
                row,
                &template,
                &format!("{written} with {}", row.case),
            );
        }
    }
}

#[tokio::test]
async fn an_integration_responses_response_template_is_saved_up_to_the_published_quota() {
    for (index, row) in ROWS.iter().enumerate() {
        let template = template_of(row.bytes);
        for patched in [false, true] {
            let gateway = Gateway::new();
            let (api, root) = create_api(&gateway, &format!("response-template-{index}")).await;
            let resource =
                resource_with_an_integration(&gateway, &api, &root, "pets", VERB).await;
            let seeded = put_integration_response(
                &gateway,
                &api,
                &resource,
                VERB,
                STATUS_CODE,
                json!({ "responseTemplates": { CONTENT_TYPE: PREVIOUS_TEMPLATE } }),
            )
            .await;
            assert_eq!(
                seeded.status, 201,
                "case {}: expected the integration response to take the template it starts \
                 with, got {} with {:?}",
                row.case, seeded.status, seeded.body
            );
            let (written, answer) = if patched {
                (
                    "UpdateIntegrationResponse",
                    gateway
                        .call(
                            "PATCH",
                            &format!(
                                "/restapis/{api}/resources/{resource}/methods/{VERB}\
                                 /integration/responses/{STATUS_CODE}"
                            ),
                            Some(json!({
                                "patchOperations": [{
                                    "op": "replace",
                                    "path": format!("/responseTemplates/{CONTENT_TYPE_TOKEN}"),
                                    "value": template,
                                }],
                            })),
                        )
                        .await,
                )
            } else {
                (
                    "PutIntegrationResponse",
                    put_integration_response(
                        &gateway,
                        &api,
                        &resource,
                        VERB,
                        STATUS_CODE,
                        json!({ "responseTemplates": { CONTENT_TYPE: template } }),
                    )
                    .await,
                )
            };
            let read =
                get_integration_response(&gateway, &api, &resource, VERB, STATUS_CODE).await;
            assert_saved(
                &answer,
                &read.body["responseTemplates"][CONTENT_TYPE],
                row,
                &template,
                &format!("{written} with {}", row.case),
            );
        }
    }
}
