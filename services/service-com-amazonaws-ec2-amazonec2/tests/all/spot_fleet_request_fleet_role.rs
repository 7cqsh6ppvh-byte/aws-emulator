// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for the role a Spot Fleet request grants the fleet —
//! `RequestSpotFleet`'s `SpotFleetRequestConfig.IamFleetRole` — with EC2 and the service that
//! OWNS roles mounted on ONE engine, exactly as the assembled router mounts them. Driven over
//! each service's own wire (`ec2Query` for EC2, `awsQuery` for IAM) through the crate's shared
//! [`super::ec2_query`] harness.
//!
//! The rule under test: `IamFleetRole` is "the Amazon Resource Name (ARN) of an Identity and
//! Access Management (IAM) role that grants the Spot Fleet the permission to request, launch,
//! terminate, and tag instances ON YOUR BEHALF". The Spot Fleet service assumes that role for
//! the CALLING account, so the configuration can only be acted on when the ARN names a role
//! that account HOLDS and whose trust policy admits the Spot Fleet service. Anything else — a
//! role of another account, which this account could never hand the service, and a role this
//! account's IAM holds nothing under — is a role the fleet could never act under, so the
//! configuration is refused `InvalidSpotFleetRequestConfig` with
//! "Parameter: SpotFleetRequestConfig.IamFleetRole is invalid." and NO fleet request is
//! created: `DescribeSpotFleetRequests` reports none afterwards.
//!
//! The rows differ along what the rule generalises over: the account the ARN names (this one
//! and three others), where the role sits in this account (the account root and a path), what
//! its trust policy admits (the Spot Fleet service, another service, nothing readable), and
//! whether IAM holds it at all. No row is the specification.

use std::sync::Arc;

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, elements, error_code, error_message, query_call_as};
use super::wire::{param, Param};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// IAM's own API version, and the access key id every call here is presented as signed by.
const IAM_API_VERSION: &str = "2010-05-08";
const ACCOUNT_KEY_ID: &str = "AKIAIOSFODNN7EXAMPLE";

/// The service principal the Spot Fleet service assumes a fleet role as.
const SPOT_FLEET_PRINCIPAL: &str = "spotfleet.amazonaws.com";

/// A trust policy that admits `principal` and nothing else.
fn trust_policy(principal: &str) -> String {
    format!(
        r#"{{"Version":"2012-10-17","Statement":[{{"Effect":"Allow","Principal":{{"Service":"{principal}"}},"Action":"sts:AssumeRole"}}]}}"#
    )
}

/// The code and the whole sentence EC2 refuses a configuration member it cannot act on with.
/// The member is named; the value the caller sent is NOT quoted back.
const INVALID_CONFIG_CODE: &str = "InvalidSpotFleetRequestConfig";
const INVALID_CONFIG_MESSAGE: &str = "Parameter: SpotFleetRequestConfig.IamFleetRole is invalid.";

/// The status every refusal in this suite is carried on.
const REFUSAL_STATUS: u16 = 400;

/// EC2 and IAM over one shared engine.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Signature verification is the emulator's own concern and is exercised elsewhere; these
    // cases are about these services' behaviour.
    router.set_request_authentication(false);
    router.register_service(ec2::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    (router, engine)
}

/// One `SpotFleetRequestConfig.<member>` form field.
fn c(member: &str, value: impl Into<String>) -> Param {
    (
        format!("SpotFleetRequestConfig.{member}"),
        value.into(),
    )
}

/// One role of THIS account, created through IAM's own `CreateRole` so the role the fleet
/// would act under is one that service holds — answering the ARN IAM reports for it.
async fn given_role(
    router: &MultiServiceRouter,
    case: &str,
    role_name: &str,
    path: Option<&str>,
    trusts: &str,
) -> String {
    let document = trust_policy(trusts);
    let mut params = vec![
        ("RoleName", role_name),
        ("AssumeRolePolicyDocument", document.as_str()),
    ];
    if let Some(path) = path {
        params.push(("Path", path));
    }
    let (status, body) = query_call_as(
        router,
        REGION,
        "iam",
        IAM_API_VERSION,
        ACCOUNT_KEY_ID,
        "CreateRole",
        &params,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateRole({role_name}) must answer HTTP 200, got {status} with body \
         {body}"
    );
    element(&body, "Arn")
        .unwrap_or_else(|| panic!("case {case:?}: CreateRole reported no role ARN: {body}"))
}

/// The ARN a role of `account` under `path` would carry, for the rows whose role IAM holds
/// nothing under and the rows naming another account.
fn role_arn(account: &str, path: &str, role_name: &str) -> String {
    format!("arn:aws:iam::{account}:role{path}{role_name}")
}

/// One `RequestSpotFleet` call whose configuration grants the fleet `fleet_role`.
async fn request_fleet(
    router: &MultiServiceRouter,
    fleet_role: &str,
    image_id: &str,
) -> (u16, String) {
    call(
        router,
        REGION,
        "RequestSpotFleet",
        &[
            c("IamFleetRole", fleet_role),
            c("TargetCapacity", "1"),
            c("LaunchSpecifications.1.ImageId", image_id),
            c("LaunchSpecifications.1.InstanceType", "t3.micro"),
        ],
    )
    .await
}

/// An AMI of the published catalog a fresh account can already see, read out of the service's
/// own state: a launch specification must name an image the account can resolve, so no id is
/// invented here.
fn catalog_image() -> String {
    let state = ec2::state::ComAmazonawsEc2Amazonec2State::default();
    state
        .images
        .keys()
        .next()
        .cloned()
        .expect("a fresh account must publish an AMI")
}

/// The fleet requests `DescribeSpotFleetRequests` reports for the account, as their ids.
async fn described_fleets(router: &MultiServiceRouter, case: &str) -> Vec<String> {
    let (status, body) = call(router, REGION, "DescribeSpotFleetRequests", &[]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeSpotFleetRequests must answer HTTP 200, got {status} with body \
         {body}"
    );
    elements(&body, "spotFleetRequestId")
}

// ---------------------------------------------------------------------------
// A role of this account that trusts the Spot Fleet service is one the fleet can act under
// ---------------------------------------------------------------------------

/// A configuration naming a role of THIS account that IAM holds and whose trust admits the
/// Spot Fleet service is served, and the fleet it creates reports that role back.
#[tokio::test]
async fn a_fleet_role_of_this_account_that_trusts_spot_fleet_is_accepted() {
    // The rows differ along where the role sits in the account and what it is called: the
    // account root, a path, and a nested path — each a role IAM holds under a different key.
    let rows: [(&str, &str, Option<&str>); 3] = [
        ("a role at the account root", "aws-ec2-spot-fleet-tagging-role", None),
        ("a role under a path", "fleet-role", Some("/service-role/")),
        (
            "a role under a nested path",
            "SpotFleet",
            Some("/service-role/ec2/"),
        ),
    ];
    let image_id = catalog_image();

    for (case, role_name, path) in rows {
        let (router, _engine) = emulator();
        let role_arn = given_role(&router, case, role_name, path, SPOT_FLEET_PRINCIPAL).await;

        let (status, body) = request_fleet(&router, &role_arn, &image_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200, got {status} with body {body}"
        );
        let fleet_id = element(&body, "spotFleetRequestId")
            .unwrap_or_else(|| panic!("case {case:?}: no fleet id in {body}"));

        // ROUND TRIP: the fleet the account holds is the one the request made, reported with
        // the role it was granted.
        let (status, body) = call(
            &router,
            REGION,
            "DescribeSpotFleetRequests",
            &[param("SpotFleetRequestId.1", &fleet_id)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeSpotFleetRequests must answer HTTP 200, got {status} with \
             body {body}"
        );
        assert_eq!(
            element(&body, "iamFleetRole").as_deref(),
            Some(role_arn.as_str()),
            "case {case:?}: expected the fleet to report the role it was granted, got {body}"
        );
    }
}

// ---------------------------------------------------------------------------
// Every role the fleet could NOT act under is refused, and no fleet is created
// ---------------------------------------------------------------------------

/// One row of the refusal table: the case, and the ARN the configuration names.
type RefusalRow = (&'static str, String);

/// Each row names a role the Spot Fleet service could never assume for this account, so the
/// configuration is refused in its own class and the account holds no fleet request afterwards.
#[tokio::test]
async fn a_role_the_fleet_could_not_act_under_is_refused_and_creates_no_fleet() {
    let image_id = catalog_image();
    let this_account = ::engine::emulator_account_id().to_string();

    // The rows differ along WHY the role is not one the fleet could act under: three other
    // accounts (whose roles this account cannot hand the service, wherever they sit), and a
    // role of this account IAM holds nothing under.
    let rows: Vec<RefusalRow> = vec![
        (
            "a role of another account at its root",
            role_arn("111122223333", "/", "aws-ec2-spot-fleet-tagging-role"),
        ),
        (
            "a role of another account under a path",
            role_arn("123456789012", "/service-role/", "fleet-role"),
        ),
        (
            "a role of a third account",
            role_arn("210987654321", "/", "SpotFleet"),
        ),
        (
            "a role of this account IAM holds nothing under",
            role_arn(&this_account, "/", "no-such-fleet-role"),
        ),
        (
            "a role of this account under a path IAM holds nothing under",
            role_arn(&this_account, "/service-role/", "no-such-fleet-role"),
        ),
    ];

    for (case, fleet_role) in rows {
        let (router, _engine) = emulator();
        // One role of this account really exists, so a refusal below is about the role the
        // configuration NAMED rather than about an IAM with nothing in it.
        given_role(
            &router,
            case,
            "aws-ec2-spot-fleet-tagging-role",
            None,
            SPOT_FLEET_PRINCIPAL,
        )
        .await;

        let (status, body) = request_fleet(&router, &fleet_role, &image_id).await;
        assert_eq!(
            status, REFUSAL_STATUS,
            "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            INVALID_CONFIG_CODE,
            "case {case:?}: expected {INVALID_CONFIG_CODE}, got {body}"
        );
        assert_eq!(
            error_message(&body),
            INVALID_CONFIG_MESSAGE,
            "case {case:?}: unexpected message in {body}"
        );
        assert!(
            element(&body, "spotFleetRequestId").is_none(),
            "case {case:?}: a refused configuration must mint no fleet id, got {body}"
        );
        let held = described_fleets(&router, case).await;
        assert!(
            held.is_empty(),
            "case {case:?}: a refused configuration must create no fleet request, got {held:?}"
        );
    }
}

/// A role of this account whose trust policy does NOT admit the Spot Fleet service is refused
/// in the same class: the fleet could not assume it either.
#[tokio::test]
async fn a_role_whose_trust_withholds_spot_fleet_is_refused() {
    // The rows differ along what the trust policy DOES admit: another service, and this
    // account's own EC2 — neither of which is the principal the fleet is assumed as.
    for (case, trusts) in [
        ("a role trusting Amazon EC2 instead", "ec2.amazonaws.com"),
        (
            "a role trusting the Spot service rather than Spot Fleet",
            "spot.amazonaws.com",
        ),
    ] {
        let (router, _engine) = emulator();
        let image_id = catalog_image();
        let role_arn = given_role(&router, case, "fleet-role", None, trusts).await;

        let (status, body) = request_fleet(&router, &role_arn, &image_id).await;
        assert_eq!(
            status, REFUSAL_STATUS,
            "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
        );
        assert_eq!(
            error_code(&body),
            INVALID_CONFIG_CODE,
            "case {case:?}: expected {INVALID_CONFIG_CODE}, got {body}"
        );
        assert_eq!(
            error_message(&body),
            INVALID_CONFIG_MESSAGE,
            "case {case:?}: unexpected message in {body}"
        );
        let held = described_fleets(&router, case).await;
        assert!(
            held.is_empty(),
            "case {case:?}: a refused configuration must create no fleet request, got {held:?}"
        );
    }
}
