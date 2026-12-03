// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the AUTHORIZATION POLICY of a Client VPN endpoint:
//! `ModifyClientVpnEndpointAuthorizationPolicy`, which creates or updates it, the
//! `GetClientVpnEndpointAuthorizationPolicy` that reads its writes back, the
//! `DeleteClientVpnEndpointAuthorizationPolicy` that takes it off again, and the
//! `DeleteClientVpnEndpoint` that takes the endpoint itself down.
//!
//! Driven over the wire the service actually speaks: `ec2Query` — an
//! `application/x-www-form-urlencoded` POST whose body carries `Action=<Operation>`, answered
//! with XML (README.md / OPERATIONS.md "Wire protocol"). ec2Query is selected by the `ec2`
//! signing name in the request's SigV4 credential scope, so every call here carries one.
//!
//! The rules under test:
//!
//! 1. A modify applies ONE authorization policy to the endpoint the request names — "A Client
//!    VPN endpoint can have one authorization policy" — out of the document, description and
//!    shadow mode it carries, and answers the state that write left the policy in: `creating`
//!    for an endpoint that had none and `updating` for one it already had, with the clock
//!    owing `active` a transition span later. The get reports every member back.
//! 2. "If a policy already exists for the endpoint, the values that you specify replace the
//!    corresponding values in the existing policy, and values that you do not specify remain
//!    unchanged", and "the default value is disabled" for a shadow mode no request has asked
//!    for.
//! 3. "This parameter is required when you create the authorization policy for a Client VPN
//!    endpoint that does not already have one": a FIRST modify carrying no document is refused
//!    and stores nothing, and a document or a description larger than the store takes is
//!    refused too.
//! 4. An endpoint the account does not hold, and an endpoint that holds no policy, are told
//!    apart: the first is refused as an endpoint that does not exist, the second as an
//!    endpoint without an authorization policy — by the get and by the delete alike.
//! 5. A delete answers the policy `deleting`, the get reports it in that state until the clock
//!    takes it off the endpoint, and a repeated delete reports the same state rather than
//!    restarting anything. Once it is off, a modify gives the endpoint a policy again.
//! 6. One `ClientToken` writes one policy: a replay of the same request reports that policy
//!    and writes nothing, while the same token carrying other values is refused; a token whose
//!    policy has been taken off the endpoint has nothing to report, so the request is served as
//!    the write it is.
//! 7. `DryRun` is a question about the CALLER, answered ahead of everything else the request
//!    names, and nothing is written.
//! 8. Deleting the endpoint takes its authorization policy with it.
//!
//! Every table row below is a distinct input along what those rules generalise over: the
//! policy document (a single statement, several statements, one carrying characters the wire
//! has to escape, and one exactly as large as the store takes), whether a description is
//! carried, which shadow mode is asked for or none at all, and — for the refusals — which part
//! of the request cannot be served.

use std::time::{Duration, Instant};

use ec2::ops::types::ClientVpnEndpoint;
use ec2::state::{
    ComAmazonawsEc2Amazonec2State as Ec2State,
    CLIENT_VPN_AUTHORIZATION_POLICY_SHADOW_MODE_DISABLED,
    CLIENT_VPN_AUTHORIZATION_POLICY_SHADOW_MODE_ENABLED,
    CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_ACTIVE, CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_CREATING,
    CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_DELETING,
    CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_UPDATING, DRY_RUN_OPERATION, DRY_RUN_OPERATION_STATUS,
    IDEMPOTENT_PARAMETER_MISMATCH, INVALID_CLIENT_VPN_ENDPOINT_AUTHORIZATION_POLICY_NOT_FOUND,
    INVALID_CLIENT_VPN_ENDPOINT_ID_NOT_FOUND, INVALID_PARAMETER_VALUE,
    MAX_CLIENT_VPN_AUTHORIZATION_POLICY_DOCUMENT_BYTES, MAX_TAG_VALUE_CHARS, MISSING_PARAMETER,
};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, error_code, unescaped};

/// The Region every call here is signed for. The Client VPN stores are per account rather
/// than per Region, so the Region only selects the ec2Query envelope.
const REGION: &str = "us-east-1";

/// The actions this suite drives.
const MODIFY: &str = "ModifyClientVpnEndpointAuthorizationPolicy";
const GET: &str = "GetClientVpnEndpointAuthorizationPolicy";
const DELETE: &str = "DeleteClientVpnEndpointAuthorizationPolicy";
const DELETE_ENDPOINT: &str = "DeleteClientVpnEndpoint";

/// A well-formed endpoint id this account holds no endpoint for: what the refusal rows name.
const ABSENT_ENDPOINT: &str = "cvpn-endpoint-0123456789abcdef1";

/// The VPC the seeded endpoints are attached to.
const ENDPOINT_VPC: &str = "vpc-00000000000000001";

/// The deadline every poll below gives up at, and how often it looks again. Generous: what is
/// waited for is the CONDITION a clock-owed move settles into, so nothing here depends on how
/// fast the host runs — all the deadline bounds is a hang, and the interval is short enough
/// that it costs many looks rather than one.
const POLL_DEADLINE: Duration = Duration::from_secs(60);
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(50);

/// One form field.
fn p(name: &str, value: &str) -> (String, String) {
    (name.to_string(), value.to_string())
}

/// One call of `action` carrying `params`, as `(status, body)`.
async fn call(
    router: &MultiServiceRouter,
    action: &str,
    params: &[(String, String)],
) -> (u16, String) {
    super::ec2_query::call(router, REGION, action, params).await
}

/// Write one Client VPN endpoint, the way `CreateClientVpnEndpoint` would, and answer the
/// `ClientVpnEndpointId` it was minted with.
fn seed_endpoint(engine: &engine::InMemoryEngine, description: &str) -> String {
    engine
        .state::<Ec2State>()
        .lock()
        .insert_client_vpn_endpoint(ClientVpnEndpoint {
            description: Some(description.to_string()),
            client_cidr_block: Some("10.100.0.0/22".to_string()),
            vpc_id: Some(ENDPOINT_VPC.to_string()),
            ..Default::default()
        })
        .expect("the store must take the Client VPN endpoint")
}

/// The form fields of one modify: the endpoint, and whichever of the policy's three members
/// the request carries.
fn modify_params(
    endpoint_id: &str,
    document: Option<&str>,
    description: Option<&str>,
    shadow_mode: Option<&str>,
) -> Vec<(String, String)> {
    let mut params = vec![p("ClientVpnEndpointId", endpoint_id)];
    if let Some(document) = document {
        params.push(p("PolicyDocument", document));
    }
    if let Some(description) = description {
        params.push(p("Description", description));
    }
    if let Some(shadow_mode) = shadow_mode {
        params.push(p("ShadowMode", shadow_mode));
    }
    params
}

/// The one `ClientVpnEndpointId` parameter the get and the delete carry.
fn endpoint_param(endpoint_id: &str) -> Vec<(String, String)> {
    vec![p("ClientVpnEndpointId", endpoint_id)]
}

/// `params` with the `DryRun` field appended.
fn with_dry_run(mut params: Vec<(String, String)>) -> Vec<(String, String)> {
    params.push(p("DryRun", "true"));
    params
}

/// What the get reports for `endpoint_id`: the four members of the policy, each with the XML
/// entities resolved, beside the body it came in.
struct Reported {
    status: u16,
    body: String,
    endpoint_id: Option<String>,
    document: Option<String>,
    description: Option<String>,
    shadow_mode: Option<String>,
    state: Option<String>,
}

/// Read the policy of `endpoint_id` back through the get.
async fn get_policy(router: &MultiServiceRouter, endpoint_id: &str) -> Reported {
    let (status, body) = call(router, GET, &endpoint_param(endpoint_id)).await;
    let read = |name: &str| element(&body, name).map(|text| unescaped(&text));
    Reported {
        status,
        endpoint_id: read("clientVpnEndpointId"),
        document: read("policyDocument"),
        description: read("description"),
        shadow_mode: read("shadowMode"),
        state: read("status"),
        body,
    }
}

/// A policy document exactly `bytes` long: a Cedar statement with a comment line padded out to
/// the size the case wants, so the SIZE of the document is the only thing the row varies.
fn document_of_exactly(bytes: usize) -> String {
    let statement = "permit(principal, action, resource);";
    let padding = bytes.saturating_sub(statement.len() + 4);
    format!("// {pad}\n{statement}", pad = "p".repeat(padding))
}

/// Look at the policy of `endpoint_id` AGAIN until the get reports `wanted`, or a deadline far
/// past the service's own transition span passes. Answers the state last seen.
async fn poll_until_policy_state(
    case: &str,
    router: &MultiServiceRouter,
    endpoint_id: &str,
    wanted: &str,
) -> Option<String> {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let reported = get_policy(router, endpoint_id).await;
        assert_eq!(
            reported.status, 200,
            "case {case:?}: expected HTTP 200 from {GET}, got {status} with body {body}",
            status = reported.status,
            body = reported.body,
        );
        if reported.state.as_deref() == Some(wanted) || Instant::now() >= deadline {
            return reported.state;
        }
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// Look for the policy of `endpoint_id` AGAIN until the get refuses it as a policy the
/// endpoint does not have, or a deadline far past the service's own transition span passes.
/// Answers the error code last seen.
async fn poll_until_policy_is_off(
    case: &str,
    router: &MultiServiceRouter,
    endpoint_id: &str,
) -> String {
    let deadline = Instant::now() + POLL_DEADLINE;
    loop {
        let reported = get_policy(router, endpoint_id).await;
        let code = error_code(&reported.body);
        if code == INVALID_CLIENT_VPN_ENDPOINT_AUTHORIZATION_POLICY_NOT_FOUND
            || Instant::now() >= deadline
        {
            assert!(
                reported.status == 200 || reported.status == 400,
                "case {case:?}: expected the get to be served or refused, got {status} with body \
                 {body}",
                status = reported.status,
                body = reported.body,
            );
            return code;
        }
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// One row of the modify table: the members the request carries and the shadow mode the policy
/// must then be reported in.
struct Row {
    case: &'static str,
    document: String,
    description: Option<&'static str>,
    shadow_mode: Option<&'static str>,
    reported_shadow_mode: &'static str,
}

/// The policies rule 1 is asserted over. They differ along every axis it generalises over: the
/// document (one statement, several statements, one carrying characters the wire has to escape,
/// and one exactly as large as the store takes), whether a description is carried, and which
/// shadow mode is asked for — including none at all, which is the default.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one permit statement, shadow mode enabled",
            document: "permit(principal, action, resource);".to_string(),
            description: Some("the engineering policy"),
            shadow_mode: Some(CLIENT_VPN_AUTHORIZATION_POLICY_SHADOW_MODE_ENABLED),
            reported_shadow_mode: CLIENT_VPN_AUTHORIZATION_POLICY_SHADOW_MODE_ENABLED,
        },
        Row {
            case: "several statements, no description, no shadow mode asked for",
            document: "permit(principal, action, resource);\nforbid(principal, action, resource) \
                       unless { context.posture == \"trusted\" };"
                .to_string(),
            description: None,
            shadow_mode: None,
            reported_shadow_mode: CLIENT_VPN_AUTHORIZATION_POLICY_SHADOW_MODE_DISABLED,
        },
        Row {
            case: "a document carrying characters the wire has to escape",
            document: "permit(principal in Group::\"eng & ops\", action, resource) when { \
                       context.hour < 18 > 6 };"
                .to_string(),
            description: Some("quotes & angles <here>"),
            shadow_mode: Some(CLIENT_VPN_AUTHORIZATION_POLICY_SHADOW_MODE_DISABLED),
            reported_shadow_mode: CLIENT_VPN_AUTHORIZATION_POLICY_SHADOW_MODE_DISABLED,
        },
        Row {
            case: "a document exactly as large as the store takes",
            document: document_of_exactly(MAX_CLIENT_VPN_AUTHORIZATION_POLICY_DOCUMENT_BYTES),
            description: Some("the largest document this store holds"),
            shadow_mode: Some(CLIENT_VPN_AUTHORIZATION_POLICY_SHADOW_MODE_ENABLED),
            reported_shadow_mode: CLIENT_VPN_AUTHORIZATION_POLICY_SHADOW_MODE_ENABLED,
        },
    ]
}

/// Rule 1: what a modify writes is what the get reports back — the document, the description,
/// the shadow mode, and the `creating` state the policy starts in, with the clock owing it
/// `active`.
#[tokio::test]
async fn a_written_policy_is_reported_with_the_members_the_request_carried() {
    for row in rows() {
        let case = row.case;
        let (router, engine) = super::ec2_query::emulator();
        let endpoint = seed_endpoint(&engine, case);

        let (status, body) = call(
            &router,
            MODIFY,
            &modify_params(
                &endpoint,
                Some(&row.document),
                row.description,
                row.shadow_mode,
            ),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from {MODIFY}, got {status} with body {body}"
        );
        assert_eq!(
            element(&body, "status").as_deref(),
            Some(CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_CREATING),
            "case {case:?}: the first modify answers the policy creating, got {body}"
        );

        let reported = get_policy(&router, &endpoint).await;
        assert_eq!(
            reported.status, 200,
            "case {case:?}: expected HTTP 200 from {GET}, got {status} with body {body}",
            status = reported.status,
            body = reported.body,
        );
        assert_eq!(
            reported.endpoint_id.as_deref(),
            Some(endpoint.as_str()),
            "case {case:?}: the policy is reported on the endpoint it was applied to, got {body}",
            body = reported.body,
        );
        assert_eq!(
            reported.document.as_deref(),
            Some(row.document.as_str()),
            "case {case:?}: expected the document the request carried, got {actual:?}",
            actual = reported.document,
        );
        assert_eq!(
            reported.description.as_deref(),
            row.description,
            "case {case:?}: expected the description the request carried, got {actual:?}",
            actual = reported.description,
        );
        assert_eq!(
            reported.shadow_mode.as_deref(),
            Some(row.reported_shadow_mode),
            "case {case:?}: expected the shadow mode the policy is evaluated in, got {actual:?}",
            actual = reported.shadow_mode,
        );

        // The move the clock owes the policy, looked for until it holds rather than waited out.
        let settled = poll_until_policy_state(
            case,
            &router,
            &endpoint,
            CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_ACTIVE,
        )
        .await;
        assert_eq!(
            settled.as_deref(),
            Some(CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_ACTIVE),
            "case {case:?}: the clock owes the policy active, got {settled:?}"
        );
    }
}

/// One row of the merge table: the members a second modify carries, and the three members the
/// get must report once it has been applied over the policy every row starts from.
struct MergeRow {
    case: &'static str,
    document: Option<&'static str>,
    description: Option<&'static str>,
    shadow_mode: Option<&'static str>,
    reported_document: &'static str,
    reported_description: Option<&'static str>,
    reported_shadow_mode: &'static str,
}

/// The document and the description every row of the merge table starts from, written with
/// shadow mode [`CLIENT_VPN_AUTHORIZATION_POLICY_SHADOW_MODE_ENABLED`].
const FIRST_DOCUMENT: &str = "permit(principal, action, resource);";
const FIRST_DESCRIPTION: &str = "the policy every row starts from";

/// Rule 2: a second modify replaces the values it specifies and leaves the rest of the policy
/// where it was, answering `updating` — one row per member a request may carry on its own.
#[tokio::test]
async fn a_second_modify_replaces_only_the_values_it_specifies() {
    let rows = vec![
        MergeRow {
            case: "only another document",
            document: Some("forbid(principal, action, resource);"),
            description: None,
            shadow_mode: None,
            reported_document: "forbid(principal, action, resource);",
            reported_description: Some(FIRST_DESCRIPTION),
            reported_shadow_mode: CLIENT_VPN_AUTHORIZATION_POLICY_SHADOW_MODE_ENABLED,
        },
        MergeRow {
            case: "only another description",
            document: None,
            description: Some("the reviewed policy"),
            shadow_mode: None,
            reported_document: FIRST_DOCUMENT,
            reported_description: Some("the reviewed policy"),
            reported_shadow_mode: CLIENT_VPN_AUTHORIZATION_POLICY_SHADOW_MODE_ENABLED,
        },
        MergeRow {
            case: "only another shadow mode",
            document: None,
            description: None,
            shadow_mode: Some(CLIENT_VPN_AUTHORIZATION_POLICY_SHADOW_MODE_DISABLED),
            reported_document: FIRST_DOCUMENT,
            reported_description: Some(FIRST_DESCRIPTION),
            reported_shadow_mode: CLIENT_VPN_AUTHORIZATION_POLICY_SHADOW_MODE_DISABLED,
        },
        MergeRow {
            case: "nothing at all beyond the endpoint",
            document: None,
            description: None,
            shadow_mode: None,
            reported_document: FIRST_DOCUMENT,
            reported_description: Some(FIRST_DESCRIPTION),
            reported_shadow_mode: CLIENT_VPN_AUTHORIZATION_POLICY_SHADOW_MODE_ENABLED,
        },
        MergeRow {
            case: "every member at once",
            document: Some("permit(principal in Group::\"finance\", action, resource);"),
            description: Some("the finance policy"),
            shadow_mode: Some(CLIENT_VPN_AUTHORIZATION_POLICY_SHADOW_MODE_DISABLED),
            reported_document: "permit(principal in Group::\"finance\", action, resource);",
            reported_description: Some("the finance policy"),
            reported_shadow_mode: CLIENT_VPN_AUTHORIZATION_POLICY_SHADOW_MODE_DISABLED,
        },
    ];

    for row in rows {
        let case = row.case;
        let (router, engine) = super::ec2_query::emulator();
        let endpoint = seed_endpoint(&engine, case);
        let (status, body) = call(
            &router,
            MODIFY,
            &modify_params(
                &endpoint,
                Some(FIRST_DOCUMENT),
                Some(FIRST_DESCRIPTION),
                Some(CLIENT_VPN_AUTHORIZATION_POLICY_SHADOW_MODE_ENABLED),
            ),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from the first {MODIFY}, got {status} with body \
             {body}"
        );

        let (status, body) = call(
            &router,
            MODIFY,
            &modify_params(&endpoint, row.document, row.description, row.shadow_mode),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from the second {MODIFY}, got {status} with body \
             {body}"
        );
        assert_eq!(
            element(&body, "status").as_deref(),
            Some(CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_UPDATING),
            "case {case:?}: a modify of a policy the endpoint already has answers it updating, \
             got {body}"
        );

        let reported = get_policy(&router, &endpoint).await;
        assert_eq!(
            (
                reported.document.as_deref(),
                reported.description.as_deref(),
                reported.shadow_mode.as_deref(),
            ),
            (
                Some(row.reported_document),
                row.reported_description,
                Some(row.reported_shadow_mode),
            ),
            "case {case:?}: expected the members the second modify left behind, got {body}",
            body = reported.body,
        );
    }
}

/// One row of the refusal table: the document and description a modify carries, the code it is
/// refused with, and whether the endpoint already has a policy when it is sent.
struct RefusedRow {
    case: &'static str,
    document: Option<String>,
    description: Option<String>,
    expected_code: &'static str,
    seeded: bool,
}

/// Rule 3: a FIRST modify carrying no policy document is refused and stores nothing, and a
/// document or description larger than the store takes is refused — at the bound the document
/// is served (above), one byte past it is not.
#[tokio::test]
async fn a_policy_this_store_cannot_hold_is_refused_and_writes_nothing() {
    let over_the_bound =
        document_of_exactly(MAX_CLIENT_VPN_AUTHORIZATION_POLICY_DOCUMENT_BYTES + 1);
    let document = "permit(principal, action, resource);".to_string();
    // One character past the bound this crate holds a caller-chosen text member of that kind
    // to (`MAX_TAG_VALUE_CHARS`), counted in CHARACTERS: a multi-byte one proves the count is
    // not of bytes.
    let over_long_description = "é".repeat(MAX_TAG_VALUE_CHARS + 1);
    let rows = vec![
        RefusedRow {
            case: "a first modify with no document at all",
            document: None,
            description: None,
            expected_code: MISSING_PARAMETER,
            seeded: false,
        },
        RefusedRow {
            case: "a first modify whose document is empty",
            document: Some(String::new()),
            description: None,
            expected_code: MISSING_PARAMETER,
            seeded: false,
        },
        RefusedRow {
            case: "a first modify whose document is one byte past the bound",
            document: Some(over_the_bound.clone()),
            description: None,
            expected_code: INVALID_PARAMETER_VALUE,
            seeded: false,
        },
        RefusedRow {
            case: "a modify of a stored policy whose document is one byte past the bound",
            document: Some(over_the_bound.clone()),
            description: None,
            expected_code: INVALID_PARAMETER_VALUE,
            seeded: true,
        },
        RefusedRow {
            case: "a first modify whose description is one character past the bound",
            document: Some(document.clone()),
            description: Some(over_long_description.clone()),
            expected_code: INVALID_PARAMETER_VALUE,
            seeded: false,
        },
        RefusedRow {
            case: "a modify of a stored policy whose description is past the bound",
            document: None,
            description: Some(over_long_description.clone()),
            expected_code: INVALID_PARAMETER_VALUE,
            seeded: true,
        },
    ];

    for row in rows {
        let case = row.case;
        let (router, engine) = super::ec2_query::emulator();
        let endpoint = seed_endpoint(&engine, case);
        let held = "permit(principal, action, resource);";
        if row.seeded {
            let (status, body) = call(
                &router,
                MODIFY,
                &modify_params(&endpoint, Some(held), None, None),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 seeding the policy, got {status} with body \
                 {body}"
            );
        }

        let (status, body) = call(
            &router,
            MODIFY,
            &modify_params(
                &endpoint,
                row.document.as_deref(),
                row.description.as_deref(),
                None,
            ),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 from {MODIFY}, got {status} with body {body}"
        );
        let code = error_code(&body);
        let expected_code = row.expected_code;
        assert_eq!(
            code, expected_code,
            "case {case:?}: expected the code {expected_code:?}, got {code:?} in {body}"
        );

        let reported = get_policy(&router, &endpoint).await;
        if row.seeded {
            assert_eq!(
                (reported.document.as_deref(), reported.description.as_deref()),
                (Some(held), None),
                "case {case:?}: expected the stored policy untouched, got {body}",
                body = reported.body,
            );
        } else {
            let code = error_code(&reported.body);
            assert_eq!(
                code, INVALID_CLIENT_VPN_ENDPOINT_AUTHORIZATION_POLICY_NOT_FOUND,
                "case {case:?}: the refused modify leaves the endpoint without a policy, got \
                 {code:?} in {body}",
                body = reported.body,
            );
        }
    }
}

/// Rule 4: an endpoint the account does not hold and an endpoint that holds no policy are told
/// apart, by the get and by the delete alike.
#[tokio::test]
async fn an_absent_endpoint_and_an_endpoint_without_a_policy_are_told_apart() {
    let (router, engine) = super::ec2_query::emulator();
    let endpoint = seed_endpoint(&engine, "an endpoint nothing has given a policy");

    // Each row: the action, the endpoint it names, and the code it is refused with.
    let rows: Vec<(&str, &str, &str, &str)> = vec![
        (
            "a get of an endpoint the account does not hold",
            GET,
            ABSENT_ENDPOINT,
            INVALID_CLIENT_VPN_ENDPOINT_ID_NOT_FOUND,
        ),
        (
            "a delete of an endpoint the account does not hold",
            DELETE,
            ABSENT_ENDPOINT,
            INVALID_CLIENT_VPN_ENDPOINT_ID_NOT_FOUND,
        ),
        (
            "a get of an endpoint that has no policy",
            GET,
            &endpoint,
            INVALID_CLIENT_VPN_ENDPOINT_AUTHORIZATION_POLICY_NOT_FOUND,
        ),
        (
            "a delete of an endpoint that has no policy",
            DELETE,
            &endpoint,
            INVALID_CLIENT_VPN_ENDPOINT_AUTHORIZATION_POLICY_NOT_FOUND,
        ),
    ];

    for (case, action, named, expected_code) in rows {
        let (status, body) = call(&router, action, &endpoint_param(named)).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400 from {action}, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, expected_code,
            "case {case:?}: expected the code {expected_code:?}, got {code:?} in {body}"
        );
    }
}

/// Rule 5: the delete answers the policy `deleting`, a repeated delete reports the same state,
/// the get reports it until the clock takes the policy off the endpoint, and a modify then
/// gives the endpoint a policy again.
#[tokio::test]
async fn a_deleted_policy_is_reported_deleting_until_the_clock_takes_it_off() {
    let case = "a policy deleted and written again";
    let (router, engine) = super::ec2_query::emulator();
    let endpoint = seed_endpoint(&engine, case);
    let document = "permit(principal, action, resource);";

    let (status, body) = call(
        &router,
        MODIFY,
        &modify_params(&endpoint, Some(document), None, None),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {MODIFY}, got {status} with body {body}"
    );

    // Two deletes in a row: the first takes the policy off, the second reports the state the
    // first left it in rather than restarting the removal.
    for round in ["the first delete", "a repeated delete"] {
        let (status, body) = call(&router, DELETE, &endpoint_param(&endpoint)).await;
        assert_eq!(
            status, 200,
            "case {case:?}, {round}: expected HTTP 200 from {DELETE}, got {status} with body \
             {body}"
        );
        assert_eq!(
            element(&body, "status").as_deref(),
            Some(CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_DELETING),
            "case {case:?}, {round}: the delete answers the policy deleting, got {body}"
        );
    }

    // The clock owes the policy's REMOVAL: the model declares no state a deleted policy could
    // be reported in, so once it falls due the endpoint has no policy at all.
    let code = poll_until_policy_is_off(case, &router, &endpoint).await;
    assert_eq!(
        code, INVALID_CLIENT_VPN_ENDPOINT_AUTHORIZATION_POLICY_NOT_FOUND,
        "case {case:?}: expected the policy to be off the endpoint, got {code:?}"
    );

    // An endpoint whose policy has been taken off is one with none, so the next modify CREATES
    // rather than updates.
    let (status, body) = call(
        &router,
        MODIFY,
        &modify_params(&endpoint, Some(document), None, None),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from the modify after the delete, got {status} with \
         body {body}"
    );
    assert_eq!(
        element(&body, "status").as_deref(),
        Some(CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_CREATING),
        "case {case:?}: a policy written again is created rather than updated, got {body}"
    );
}

/// Rule 6: one `ClientToken` writes one policy — a replay of the same request reports that
/// policy and writes nothing, while the same token carrying another document is refused.
#[tokio::test]
async fn one_client_token_writes_one_policy() {
    let case = "a modify replayed with its own token";
    let (router, engine) = super::ec2_query::emulator();
    let endpoint = seed_endpoint(&engine, case);
    let document = "permit(principal, action, resource);";
    let token = "9f4a1c2e-1111-4a2b-8c3d-5e6f70819a2b";

    let mut params = modify_params(&endpoint, Some(document), Some("the first write"), None);
    params.push(p("ClientToken", token));
    let (status, body) = call(&router, MODIFY, &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {MODIFY}, got {status} with body {body}"
    );
    assert_eq!(
        element(&body, "status").as_deref(),
        Some(CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_CREATING),
        "case {case:?}: the first modify answers the policy creating, got {body}"
    );

    // The replay writes nothing, so it answers the state the policy has reached — never the
    // `updating` a second write would have answered.
    let (status, body) = call(&router, MODIFY, &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from the replayed {MODIFY}, got {status} with body \
         {body}"
    );
    let replayed = element(&body, "status");
    assert!(
        replayed.as_deref() == Some(CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_CREATING)
            || replayed.as_deref() == Some(CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_ACTIVE),
        "case {case:?}: a replay reports the policy it already wrote, got {replayed:?} in {body}"
    );

    // The same token asking for another policy names one the caller did not ask for.
    let mut mismatched = modify_params(
        &endpoint,
        Some("forbid(principal, action, resource);"),
        Some("the first write"),
        None,
    );
    mismatched.push(p("ClientToken", token));
    let (status, body) = call(&router, MODIFY, &mismatched).await;
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400 from the mismatched {MODIFY}, got {status} with body \
         {body}"
    );
    let code = error_code(&body);
    assert_eq!(
        code, IDEMPOTENT_PARAMETER_MISMATCH,
        "case {case:?}: expected the code {IDEMPOTENT_PARAMETER_MISMATCH:?}, got {code:?} in \
         {body}"
    );

    let reported = get_policy(&router, &endpoint).await;
    assert_eq!(
        (reported.document.as_deref(), reported.description.as_deref()),
        (Some(document), Some("the first write")),
        "case {case:?}: expected the policy the first write stored, got {body}",
        body = reported.body,
    );

    // A token whose policy has been taken off the endpoint names nothing to report as already
    // written, so the same request is served as the write it is rather than as a replay.
    let (status, body) = call(&router, DELETE, &endpoint_param(&endpoint)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {DELETE}, got {status} with body {body}"
    );
    let code = poll_until_policy_is_off(case, &router, &endpoint).await;
    assert_eq!(
        code, INVALID_CLIENT_VPN_ENDPOINT_AUTHORIZATION_POLICY_NOT_FOUND,
        "case {case:?}: expected the policy to be off the endpoint, got {code:?}"
    );
    let (status, body) = call(&router, MODIFY, &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 replaying the write after the delete, got {status} \
         with body {body}"
    );
    assert_eq!(
        element(&body, "status").as_deref(),
        Some(CLIENT_VPN_AUTHORIZATION_POLICY_STATUS_CREATING),
        "case {case:?}: the request is served as the write it is, got {body}"
    );
    let reported = get_policy(&router, &endpoint).await;
    assert_eq!(
        (reported.document.as_deref(), reported.description.as_deref()),
        (Some(document), Some("the first write")),
        "case {case:?}: expected the policy that write stored, got {body}",
        body = reported.body,
    );
}

/// One dry-run row: what the rest of the request would otherwise have met, the action, and the
/// form fields it carries.
struct DryRunRow {
    case: &'static str,
    action: &'static str,
    params: Vec<(String, String)>,
}

/// Rule 7: a dry run of each of the three operations is answered the permitted verdict ahead of
/// everything else the request names, and the endpoint's policy is exactly the one it had.
#[tokio::test]
async fn a_dry_run_is_answered_the_permitted_verdict_and_writes_nothing() {
    let (router, engine) = super::ec2_query::emulator();
    let with_policy = seed_endpoint(&engine, "the endpoint that has a policy");
    let without_policy = seed_endpoint(&engine, "the endpoint that has none");
    let document = "permit(principal, action, resource);";
    let (status, body) = call(
        &router,
        MODIFY,
        &modify_params(&with_policy, Some(document), Some("the stored policy"), None),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 seeding the policy, got {status} with body {body}"
    );

    // Each row: the action, and the request the flag rides on — one that would have been
    // served, and one that would have been refused.
    let rows = vec![
        DryRunRow {
            case: "a modify that would have written a policy",
            action: MODIFY,
            params: modify_params(
                &without_policy,
                Some("forbid(principal, action, resource);"),
                None,
                None,
            ),
        },
        DryRunRow {
            case: "a modify that would have updated a policy",
            action: MODIFY,
            params: modify_params(
                &with_policy,
                Some("forbid(principal, action, resource);"),
                Some("another description"),
                Some(CLIENT_VPN_AUTHORIZATION_POLICY_SHADOW_MODE_ENABLED),
            ),
        },
        DryRunRow {
            case: "a modify that would have been refused for its missing document",
            action: MODIFY,
            params: modify_params(&without_policy, None, None, None),
        },
        DryRunRow {
            case: "a get that would have been served",
            action: GET,
            params: endpoint_param(&with_policy),
        },
        DryRunRow {
            case: "a get of an endpoint the account does not hold",
            action: GET,
            params: endpoint_param(ABSENT_ENDPOINT),
        },
        DryRunRow {
            case: "a delete that would have been served",
            action: DELETE,
            params: endpoint_param(&with_policy),
        },
        DryRunRow {
            case: "a delete of an endpoint that has no policy",
            action: DELETE,
            params: endpoint_param(&without_policy),
        },
    ];

    for row in rows {
        let case = row.case;
        let action = row.action;
        let (status, body) = call(&router, action, &with_dry_run(row.params)).await;
        assert_eq!(
            status, DRY_RUN_OPERATION_STATUS,
            "case {case:?}: expected HTTP {DRY_RUN_OPERATION_STATUS} from {action}, got {status} \
             with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, DRY_RUN_OPERATION,
            "case {case:?}: expected the code {DRY_RUN_OPERATION:?}, got {code:?} in {body}"
        );

        let reported = get_policy(&router, &with_policy).await;
        assert_eq!(
            (reported.document.as_deref(), reported.description.as_deref()),
            (Some(document), Some("the stored policy")),
            "case {case:?}: expected the stored policy untouched, got {body}",
            body = reported.body,
        );
        let none_yet = get_policy(&router, &without_policy).await;
        let code = error_code(&none_yet.body);
        assert_eq!(
            code, INVALID_CLIENT_VPN_ENDPOINT_AUTHORIZATION_POLICY_NOT_FOUND,
            "case {case:?}: expected the other endpoint to still have no policy, got {code:?} in \
             {body}",
            body = none_yet.body,
        );
    }
}

/// Rule 8: the authorization policy is a policy ON an endpoint, so taking the endpoint down
/// takes the policy with it.
#[tokio::test]
async fn deleting_the_endpoint_takes_its_authorization_policy_with_it() {
    let case = "an endpoint deleted while it has a policy";
    let (router, engine) = super::ec2_query::emulator();
    let endpoint = seed_endpoint(&engine, case);
    let (status, body) = call(
        &router,
        MODIFY,
        &modify_params(
            &endpoint,
            Some("permit(principal, action, resource);"),
            None,
            None,
        ),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {MODIFY}, got {status} with body {body}"
    );

    let (status, body) = call(&router, DELETE_ENDPOINT, &endpoint_param(&endpoint)).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {DELETE_ENDPOINT}, got {status} with body {body}"
    );

    // Read against the store rather than through a call, so what is asserted is that the
    // policy is GONE and not which of the two refusals a later get would word.
    let held = engine
        .state::<Ec2State>()
        .lock()
        .client_vpn_authorization_policy(&endpoint)
        .cloned();
    assert!(
        held.is_none(),
        "case {case:?}: expected the endpoint's policy to go with it, got {held:?}"
    );
}
