// SPDX-License-Identifier: CC0-1.0

//! Who the usage of a VPC endpoint is CHARGED to, driven over the wire the service speaks
//! (`ec2Query`: an `application/x-www-form-urlencoded` POST answered with XML, README.md /
//! OPERATIONS.md "Wire protocol").
//!
//! The rule under test: "modifies the billing account for VPC endpoint usage/charges" — one
//! setting belongs to ONE scope ("the scope of usage/charges for which the billing account is
//! being modified"), so a call records the scope it names paired with the account it names on
//! the endpoint it names, REPLACES the pairing that scope already carried, and leaves every
//! other scope's alone. The endpoint reports the whole set back afterwards — to its consumer
//! through `DescribeVpcEndpoints` ("the payer responsibility settings for the endpoint",
//! `VpcEndpoint$PayerResponsibilities`) and to the owner of the service it connects to through
//! `DescribeVpcEndpointConnections` (the same sentence).
//!
//! The rows span what that generalises over: every scope the model publishes crossed with
//! every payer account it publishes (the catalogs are read from the model's own value sets
//! rather than written out here), how many scopes one endpoint carries, and which of them a
//! later call re-settles. The refusal rows span which member is at fault, and each asserts the
//! endpoint's settings are left as they were — a payer account outside the published set being
//! a PARAMETER error of this service (`InvalidParameter` with the sentence EC2 words for that
//! class) rather than the framework's generic model-constraint refusal.

use ec2::ops::types::{PAYER_RESPONSIBILITY_SCOPE_VALUES, PAYER_RESPONSIBILITY_TYPE_VALUES};
use ec2::state::ComAmazonawsEc2Amazonec2State as Ec2State;
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, error_code, error_message, filters};
use super::wire::{child, child_text, document, param, set_items, Param};

/// The Region every call here is signed for, and so the Region the service is hosted in.
const REGION: &str = "us-east-1";

/// The VPC the endpoints are created in, and the one subnet they are served from.
const VPC_CIDR: &str = "10.91.0.0/16";
const SUBNET_CIDR: &str = "10.91.1.0/24";

/// A well-formed VPC endpoint id no account holds, for the row that must be refused.
const UNKNOWN_ENDPOINT: &str = "vpce-00000000000000000";

/// One `action` call carrying `params`, as its HTTP status and XML body.
async fn attempt(router: &MultiServiceRouter, action: &str, params: &[Param]) -> (u16, String) {
    call(router, REGION, action, params).await
}

/// One `action` call that has to succeed, and the body it answered.
async fn ok(case: &str, router: &MultiServiceRouter, action: &str, params: &[Param]) -> String {
    let (status, body) = attempt(router, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {action}, got {status} with body {body}"
    );
    body
}

/// The payer responsibility settings a response reports: each `<item>` of the first
/// `payerResponsibilitySet` in the body, as (scope, payer responsibility type) pairs in the
/// order the service listed them.
fn reported_settings(case: &str, body: &str) -> Vec<(String, String)> {
    let parsed = document(case, body);
    let Some(owner) = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "payerResponsibilitySet").is_some())
    else {
        return Vec::new();
    };
    set_items(owner, "payerResponsibilitySet")
        .into_iter()
        .map(|item| {
            (
                child_text(item, "scope").unwrap_or_default(),
                child_text(item, "payerResponsibilityType").unwrap_or_default(),
            )
        })
        .collect()
}

/// One `ModifyVpcEndpointPayerResponsibility` call, as its status and body.
async fn modify(router: &MultiServiceRouter, params: &[Param]) -> (u16, String) {
    attempt(router, "ModifyVpcEndpointPayerResponsibility", params).await
}

/// Charge the usage of `endpoint_id` inside `scope` to `payer`, and answer the settings the
/// call reported.
async fn charge(
    case: &str,
    router: &MultiServiceRouter,
    endpoint_id: &str,
    scope: &str,
    payer: &str,
) -> Vec<(String, String)> {
    let body = ok(
        case,
        router,
        "ModifyVpcEndpointPayerResponsibility",
        &[
            param("VpcEndpointId", endpoint_id),
            param("Scope", scope),
            param("PayerResponsibility", payer),
        ],
    )
    .await;
    assert_eq!(
        element(&body, "vpcEndpointId").as_deref(),
        Some(endpoint_id),
        "case {case:?}: the call names the endpoint it modified, got {body}"
    );
    reported_settings(case, &body)
}

/// The settings `DescribeVpcEndpoints` reports for `endpoint_id`.
async fn described_settings(
    case: &str,
    router: &MultiServiceRouter,
    endpoint_id: &str,
) -> Vec<(String, String)> {
    let body = ok(
        case,
        router,
        "DescribeVpcEndpoints",
        &[param("VpcEndpointId.1", endpoint_id)],
    )
    .await;
    reported_settings(case, &body)
}

/// The settings the owner of `service_id` reads off the connection `endpoint_id` made to it.
async fn connection_settings(
    case: &str,
    router: &MultiServiceRouter,
    service_id: &str,
    endpoint_id: &str,
) -> Vec<(String, String)> {
    let body = ok(
        case,
        router,
        "DescribeVpcEndpointConnections",
        &filters(&[("service-id", &[service_id])]),
    )
    .await;
    let parsed = document(case, &body);
    let connection = parsed
        .descendants()
        .find(|node| {
            node.is_element()
                && child_text(*node, "vpcEndpointId").as_deref() == Some(endpoint_id)
        })
        .unwrap_or_else(|| {
            panic!("case {case:?}: no connection for {endpoint_id} in {body}")
        });
    set_items(connection, "payerResponsibilitySet")
        .into_iter()
        .map(|item| {
            (
                child_text(item, "scope").unwrap_or_default(),
                child_text(item, "payerResponsibilityType").unwrap_or_default(),
            )
        })
        .collect()
}

/// The network and the endpoint service every test here drives.
struct Fixture {
    router: MultiServiceRouter,
    /// The engine the service is mounted on, so the suite that pins the STORE's own bound can
    /// reach the writer directly.
    engine: std::sync::Arc<engine::InMemoryEngine>,
    vpc_id: String,
    subnet_id: String,
    /// The account's own endpoint service, which waived acceptance — so an endpoint to it
    /// records a connection its owner reads straight away.
    service_id: String,
    /// The name consumers reach that service by.
    service_name: String,
}

async fn fixture() -> Fixture {
    let (router, engine) = super::ec2_query::emulator();
    let vpc = ok("the VPC", &router, "CreateVpc", &[param("CidrBlock", VPC_CIDR)]).await;
    let vpc_id = element(&vpc, "vpcId").unwrap_or_default();
    let subnet = ok(
        "the subnet",
        &router,
        "CreateSubnet",
        &[param("VpcId", &vpc_id), param("CidrBlock", SUBNET_CIDR)],
    )
    .await;
    let subnet_id = element(&subnet, "subnetId").unwrap_or_default();
    // A load balancer is a resource of another service, so what the configuration stores is
    // the ARN the request names.
    let load_balancer_arn = format!(
        "arn:aws:elasticloadbalancing:{REGION}:{account}:loadbalancer/net/payer/0123456789abcdef",
        account = engine::emulator_account_id(),
    );
    let service = ok(
        "the endpoint service",
        &router,
        "CreateVpcEndpointServiceConfiguration",
        &[
            param("NetworkLoadBalancerArn.1", &load_balancer_arn),
            param("AcceptanceRequired", "false"),
        ],
    )
    .await;
    Fixture {
        router,
        engine,
        vpc_id,
        subnet_id,
        service_id: element(&service, "serviceId").unwrap_or_default(),
        service_name: element(&service, "serviceName").unwrap_or_default(),
    }
}

/// One interface endpoint of the fixture's VPC to the fixture's service, as its id.
async fn endpoint(case: &str, fixture: &Fixture) -> String {
    let body = ok(
        case,
        &fixture.router,
        "CreateVpcEndpoint",
        &[
            param("VpcId", &fixture.vpc_id),
            param("VpcEndpointType", "Interface"),
            param("ServiceName", &fixture.service_name),
            param("SubnetId.1", &fixture.subnet_id),
        ],
    )
    .await;
    element(&body, "vpcEndpointId")
        .unwrap_or_else(|| panic!("case {case:?}: a create reports the endpoint it made: {body}"))
}

/// THE RULE, over the whole class: every scope the model publishes, crossed with every payer
/// account it publishes, is recorded on the endpoint the request names and reported back by
/// the call and by the describe.
#[tokio::test]
async fn every_scope_and_payer_the_model_publishes_is_recorded_on_the_endpoint() {
    let fixture = fixture().await;
    // The catalogs are the model's own value sets for `PayerResponsibilityScope` and
    // `PayerResponsibilityType` (`smithy_query(query="shape",shape="PayerResponsibilityScope")`),
    // so a member added to either is covered here without this file being edited.
    for scope in PAYER_RESPONSIBILITY_SCOPE_VALUES {
        for payer in PAYER_RESPONSIBILITY_TYPE_VALUES {
            let case = format!("{scope} charged to {payer}");
            // A FRESH endpoint per row, so what the row asserts is this call's own work.
            let endpoint_id = endpoint(&case, &fixture).await;
            let before = described_settings(&case, &fixture.router, &endpoint_id).await;
            assert!(
                before.is_empty(),
                "case {case:?}: a new endpoint carries no payer responsibility setting, got \
                 {before:?}"
            );

            let expected = vec![((*scope).to_string(), (*payer).to_string())];
            let reported = charge(&case, &fixture.router, &endpoint_id, scope, payer).await;
            assert_eq!(
                reported, expected,
                "case {case:?}: expected the call to report {expected:?}, got {reported:?}"
            );
            let described = described_settings(&case, &fixture.router, &endpoint_id).await;
            assert_eq!(
                described, expected,
                "case {case:?}: expected the describe to report {expected:?}, got {described:?}"
            );
        }
    }
}

/// One step of the sequence a single endpoint is settled through.
struct Step {
    case: &'static str,
    /// The scope this step settles.
    scope: &'static str,
    /// The account that scope's charges go to.
    payer: &'static str,
    /// The whole set the endpoint carries afterwards, in the order the service reports it.
    expected: Vec<(&'static str, &'static str)>,
}

/// A set of (scope, payer) pairs as a response reports them.
fn settings(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(scope, payer)| ((*scope).to_string(), (*payer).to_string()))
        .collect()
}

/// One scope's setting does not disturb another's, and settling a scope a second time
/// REPLACES that scope's pairing rather than listing it twice.
#[tokio::test]
async fn a_scope_is_settled_once_and_the_other_scopes_are_left_alone() {
    let fixture = fixture().await;
    let endpoint_id = endpoint("the endpoint every step settles", &fixture).await;
    let endpoint_charges = "vpc-endpoint-charges";
    let gateway_charges = "resource-gateway-charges";
    let endpoint_account = "vpc-endpoint-account";
    let service_account = "vpc-endpoint-service-account";
    let gateway_account = "resource-gateway-account";

    let steps: Vec<Step> = vec![
        Step {
            case: "the first scope settled",
            scope: endpoint_charges,
            payer: endpoint_account,
            expected: vec![(endpoint_charges, endpoint_account)],
        },
        Step {
            case: "a second scope settled beside it",
            scope: gateway_charges,
            payer: gateway_account,
            expected: vec![
                (gateway_charges, gateway_account),
                (endpoint_charges, endpoint_account),
            ],
        },
        Step {
            case: "the first scope settled again, on another account",
            scope: endpoint_charges,
            payer: service_account,
            expected: vec![
                (gateway_charges, gateway_account),
                (endpoint_charges, service_account),
            ],
        },
        Step {
            case: "the same scope settled on the account it already carries",
            scope: endpoint_charges,
            payer: service_account,
            expected: vec![
                (gateway_charges, gateway_account),
                (endpoint_charges, service_account),
            ],
        },
    ];

    for step in steps {
        let case = step.case;
        let expected = settings(&step.expected);
        let reported = charge(case, &fixture.router, &endpoint_id, step.scope, step.payer).await;
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the call to report {expected:?}, got {reported:?}"
        );
        let described = described_settings(case, &fixture.router, &endpoint_id).await;
        assert_eq!(
            described, expected,
            "case {case:?}: expected the describe to report {expected:?}, got {described:?}"
        );
    }
}

/// The owner of the service the endpoint connects to reads the SAME settings off its
/// connection as the endpoint's own consumer reads off the endpoint.
#[tokio::test]
async fn the_services_owner_reads_the_same_settings_off_the_connection() {
    let fixture = fixture().await;
    let case = "an endpoint to the account's own service";
    let endpoint_id = endpoint(case, &fixture).await;
    let before = connection_settings(case, &fixture.router, &fixture.service_id, &endpoint_id).await;
    assert!(
        before.is_empty(),
        "case {case:?}: a new connection carries no payer responsibility setting, got {before:?}"
    );

    for (scope, payer) in [
        ("vpc-endpoint-charges", "vpc-endpoint-service-account"),
        ("resource-gateway-charges", "resource-gateway-account"),
    ] {
        let case = format!("{scope} charged to {payer}, read off the connection");
        let reported = charge(&case, &fixture.router, &endpoint_id, scope, payer).await;
        let connection =
            connection_settings(&case, &fixture.router, &fixture.service_id, &endpoint_id).await;
        assert_eq!(
            connection, reported,
            "case {case:?}: expected the connection to report {reported:?}, got {connection:?}"
        );
    }
}

/// A refused call changes nothing: each row names a member at fault and the refusal it earns,
/// and the endpoint carries the setting it already had afterwards.
#[tokio::test]
async fn a_refused_call_leaves_the_endpoints_settings_as_they_were() {
    let fixture = fixture().await;
    let endpoint_id = endpoint("the endpoint the rows aim at", &fixture).await;
    let settled = settings(&[("vpc-endpoint-charges", "vpc-endpoint-account")]);
    let reported = charge(
        "the setting the rows must not disturb",
        &fixture.router,
        &endpoint_id,
        "vpc-endpoint-charges",
        "vpc-endpoint-account",
    )
    .await;
    assert_eq!(
        reported, settled,
        "the fixture setting must be recorded first, got {reported:?}"
    );

    // (case, the parameters, the status, the code — None where the refusal's code is the
    // request boundary's rather than this operation's)
    let rows: Vec<(&str, Vec<Param>, u16, Option<&str>)> = vec![
        (
            "a well-formed endpoint id this account holds no endpoint for",
            vec![
                param("VpcEndpointId", UNKNOWN_ENDPOINT),
                param("Scope", "vpc-endpoint-charges"),
                param("PayerResponsibility", "vpc-endpoint-account"),
            ],
            400,
            Some("InvalidVpcEndpointId.NotFound"),
        ),
        (
            "a value that is not an endpoint id at all",
            vec![
                param("VpcEndpointId", "not-an-endpoint"),
                param("Scope", "vpc-endpoint-charges"),
                param("PayerResponsibility", "vpc-endpoint-account"),
            ],
            400,
            Some("InvalidVpcEndpointId.Malformed"),
        ),
        (
            "an endpoint service id of another id space",
            vec![
                param("VpcEndpointId", &endpoint_id),
                param("ServiceId", &endpoint_id),
                param("Scope", "vpc-endpoint-charges"),
                param("PayerResponsibility", "vpc-endpoint-account"),
            ],
            400,
            Some("InvalidVpcEndpointServiceId.Malformed"),
        ),
        (
            "a scope outside the enum",
            vec![
                param("VpcEndpointId", &endpoint_id),
                param("Scope", "everything-charges"),
                param("PayerResponsibility", "vpc-endpoint-account"),
            ],
            400,
            None,
        ),
        (
            "a payer account outside the enum",
            vec![
                param("VpcEndpointId", &endpoint_id),
                param("Scope", "vpc-endpoint-charges"),
                param("PayerResponsibility", "somebody-elses-account"),
            ],
            400,
            Some("InvalidParameter"),
        ),
        (
            "a dry run by a caller that holds the permission",
            vec![
                param("VpcEndpointId", &endpoint_id),
                param("Scope", "resource-gateway-charges"),
                param("PayerResponsibility", "resource-gateway-account"),
                param("DryRun", "true"),
            ],
            412,
            Some("DryRunOperation"),
        ),
    ];

    for (case, params, expected_status, expected_code) in rows {
        let (status, body) = modify(&fixture.router, &params).await;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected HTTP {expected_status}, got {status} with body {body}"
        );
        if let Some(expected_code) = expected_code {
            assert_eq!(
                error_code(&body).as_str(),
                expected_code,
                "case {case:?}: expected {expected_code}, got {body}"
            );
        }
        let described = described_settings(case, &fixture.router, &endpoint_id).await;
        assert_eq!(
            described, settled,
            "case {case:?}: expected the endpoint to still carry {settled:?}, got {described:?}"
        );
    }

    // The sentence an unknown endpoint id is refused with names the resource and the id the
    // REQUEST sent, the way every refusal of a `VpcEndpointId` in this service words it.
    let case = "the sentence an unknown endpoint id earns";
    let (_, body) = modify(
        &fixture.router,
        &[
            param("VpcEndpointId", UNKNOWN_ENDPOINT),
            param("Scope", "vpc-endpoint-charges"),
            param("PayerResponsibility", "vpc-endpoint-account"),
        ],
    )
    .await;
    assert_eq!(
        error_message(&body),
        format!("The Vpc Endpoint Id '{UNKNOWN_ENDPOINT}' does not exist"),
        "case {case:?}: expected the sentence naming the endpoint id, got {body}"
    );
}

/// THE RULE for a value the service does not publish: a `PayerResponsibility` outside the set
/// EC2 publishes is a PARAMETER error of this service — HTTP 400 `InvalidParameter`, the code
/// an EC2 client branches on, with the sentence EC2 words for that class, which names the
/// accounts it accepts and echoes nothing of the request — and never the generic
/// model-constraint refusal the framework would give, which carries no EC2 code at all.
///
/// The rows span what that generalises over: what the value LOOKS like (a plausible billing
/// word, a published value in another case, an account id, an empty-looking token, a value far
/// longer than any EC2 publishes) crossed with every scope the model publishes — the refusal
/// belongs to the member's own value set, not to the scope beside it.
#[tokio::test]
async fn a_payer_account_outside_the_published_set_is_refused_as_a_parameter_error() {
    let fixture = fixture().await;
    let endpoint_id = endpoint("the endpoint the rows aim at", &fixture).await;
    let settled = settings(&[("vpc-endpoint-charges", "vpc-endpoint-account")]);
    charge(
        "the setting the refused rows must not disturb",
        &fixture.router,
        &endpoint_id,
        "vpc-endpoint-charges",
        "vpc-endpoint-account",
    )
    .await;

    // The sentence AWS words for this class. Written out here rather than built from the
    // crate's own template, so the test pins the WORDS a client reads.
    let expected_message =
        "Invalid payer responsibility. Valid values are: vpc-endpoint-account, \
         vpc-endpoint-service-account";

    // (case, the value the request sends) — each outside the set the service publishes.
    let values: Vec<(&str, String)> = vec![
        ("a plausible billing word", "requester-pays".to_string()),
        (
            "a published value in upper case",
            "VPC-ENDPOINT-ACCOUNT".to_string(),
        ),
        (
            "a published value with a trailing word",
            "vpc-endpoint-account-2".to_string(),
        ),
        ("an account id", engine::emulator_account_id().to_string()),
        ("a single character", "x".to_string()),
        (
            "a value far longer than any EC2 publishes",
            "a".repeat(4000),
        ),
    ];

    for scope in PAYER_RESPONSIBILITY_SCOPE_VALUES {
        for (case, value) in &values {
            let case = format!("{case}, in the scope {scope}");
            let (status, body) = modify(
                &fixture.router,
                &[
                    param("VpcEndpointId", &endpoint_id),
                    param("Scope", scope),
                    param("PayerResponsibility", value),
                ],
            )
            .await;
            assert_eq!(
                status, 400,
                "case {case:?}: expected HTTP 400, got {status} with body {body}"
            );
            assert_eq!(
                error_code(&body).as_str(),
                "InvalidParameter",
                "case {case:?}: expected the service's own parameter-error code, got {body}"
            );
            assert_eq!(
                error_message(&body),
                expected_message,
                "case {case:?}: expected the sentence AWS words for this class, got {body}"
            );
            let described = described_settings(&case, &fixture.router, &endpoint_id).await;
            assert_eq!(
                described, settled,
                "case {case:?}: expected the endpoint to still carry {settled:?}, got \
                 {described:?}"
            );
        }
    }

    // The other half of the rule: every value the service DOES publish is accepted, so the
    // refusal above is about the value set and not about the member.
    for payer in PAYER_RESPONSIBILITY_TYPE_VALUES {
        let case = format!("the published value {payer}");
        let reported = charge(
            &case,
            &fixture.router,
            &endpoint_id,
            "vpc-endpoint-charges",
            payer,
        )
        .await;
        assert_eq!(
            reported,
            settings(&[("vpc-endpoint-charges", payer)]),
            "case {case:?}: expected the published value to be recorded, got {reported:?}"
        );
    }
}

/// A request carrying none of the members the operation needs is told which parameter is
/// missing rather than answered as a modification of nothing.
#[tokio::test]
async fn a_request_missing_a_required_member_is_refused() {
    let fixture = fixture().await;
    let endpoint_id = endpoint("the endpoint the rows aim at", &fixture).await;

    // (case, the parameters the request carries)
    let rows: Vec<(&str, Vec<Param>)> = vec![
        (
            "no endpoint id",
            vec![
                param("Scope", "vpc-endpoint-charges"),
                param("PayerResponsibility", "vpc-endpoint-account"),
            ],
        ),
        (
            "no scope",
            vec![
                param("VpcEndpointId", &endpoint_id),
                param("PayerResponsibility", "vpc-endpoint-account"),
            ],
        ),
        (
            "no payer account",
            vec![
                param("VpcEndpointId", &endpoint_id),
                param("Scope", "vpc-endpoint-charges"),
            ],
        ),
    ];

    for (case, params) in rows {
        let (status, body) = modify(&fixture.router, &params).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} with body {body}"
        );
        let described = described_settings(case, &fixture.router, &endpoint_id).await;
        assert!(
            described.is_empty(),
            "case {case:?}: a refused request records no setting, got {described:?}"
        );
    }
}

/// The STORE's own bound: its writer holds both values to the sets the model publishes, so a
/// value outside either one is stored for nothing, and no number of calls can leave an
/// endpoint carrying more settings than there are published scopes.
#[tokio::test]
async fn the_store_holds_one_setting_per_scope_the_model_publishes() {
    let fixture = fixture().await;
    let endpoint_id = endpoint("the endpoint the writer is driven against", &fixture).await;
    let settled = settings(&[("vpc-endpoint-charges", "vpc-endpoint-account")]);
    charge(
        "the setting the undeclared values must not disturb",
        &fixture.router,
        &endpoint_id,
        "vpc-endpoint-charges",
        "vpc-endpoint-account",
    )
    .await;

    let store = fixture.engine.state::<Ec2State>();

    // (case, the scope, the payer account) — each outside the set the model publishes for its
    // member, the last one far longer than any value EC2 declares.
    let rows: Vec<(&str, String, String)> = vec![
        (
            "a scope the model does not publish",
            "everything-charges".to_string(),
            "vpc-endpoint-account".to_string(),
        ),
        (
            "a payer account the model does not publish",
            "vpc-endpoint-charges".to_string(),
            "somebody-elses-account".to_string(),
        ),
        (
            "a scope of four thousand characters",
            "x".repeat(4000),
            "vpc-endpoint-account".to_string(),
        ),
    ];

    for (case, scope, payer) in rows {
        let written = store
            .lock()
            .set_vpc_endpoint_payer_responsibility(&endpoint_id, &scope, &payer);
        assert!(
            written.is_none(),
            "case {case:?}: a value outside the model's own set stores nothing, got {written:?}"
        );
        let described = described_settings(case, &fixture.router, &endpoint_id).await;
        assert_eq!(
            described, settled,
            "case {case:?}: expected the endpoint to still carry {settled:?}, got {described:?}"
        );
    }

    // Every published pairing, settled over and over: the record holds one entry per scope
    // however many calls arrive.
    for _ in 0..8 {
        for scope in PAYER_RESPONSIBILITY_SCOPE_VALUES {
            for payer in PAYER_RESPONSIBILITY_TYPE_VALUES {
                let case = format!("{scope} charged to {payer}, settled again");
                let reported = charge(&case, &fixture.router, &endpoint_id, scope, payer).await;
                assert!(
                    reported.len() <= PAYER_RESPONSIBILITY_SCOPE_VALUES.len(),
                    "case {case:?}: expected at most {} settings, got {reported:?}",
                    PAYER_RESPONSIBILITY_SCOPE_VALUES.len()
                );
            }
        }
    }
    let described = described_settings(
        "every published pairing settled eight times over",
        &fixture.router,
        &endpoint_id,
    )
    .await;
    assert_eq!(
        described.len(),
        PAYER_RESPONSIBILITY_SCOPE_VALUES.len(),
        "expected one setting per published scope, got {described:?}"
    );
}
