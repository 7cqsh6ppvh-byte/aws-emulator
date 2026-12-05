// SPDX-License-Identifier: CC0-1.0

//! What the `OperatorRole` permission gate is allowed to refuse on.
//!
//! The rule under test: the permission half of the `OperatorRole` gate decides on the
//! identity-based policy documents IAM ANSWERED for the role, and an IAM policy set grants
//! only what one of its statements allows — so a set that was READ and allows neither
//! `ec2:CreateNetworkInterface` nor `ec2:DeleteNetworkInterface`, the EMPTY set a role
//! carrying no identity-based policy at all answers with included, withholds them and earns
//! the modelled `InvalidParameterValueException`. Only a set this emulator could not read —
//! an attachment that resolves to a document this account does not hold — states nothing
//! about the permissions in force on the role, so such a create is ACCEPTED (HTTP 202,
//! `State` `PENDING`) and the connector it minted is readable.
//!
//! The rows differ along what IAM holds for the role's permissions: nothing at all, an
//! attachment whose document is unheld, an unheld attachment beside a readable grant, a
//! grant through an inline policy, a grant through an attached customer-managed policy, a
//! grant through an attached policy of AWS's own catalog, and the three readable sets that
//! withhold (another action, half of the pair, and a grant an explicit `Deny` overrides).
//!
//! The assume half of the gate is untouched here and stays in `referenced_resources`: every
//! role below trusts Lambda.

use serde_json::json;

use crate::network_connector_lifecycle::{at, create, get, text, vpc_egress};
use crate::referenced_resources::{
    allowing, assert_refused, trust, Wired, ENI_ACTIONS, LAMBDA_PRINCIPAL,
};

/// The sentence a role whose READ policy set withholds the interface actions is refused
/// with.
const UNAUTHORIZED: &str = "Encountered unauthorized operation while calling EC2 due to \
                            invalid ConnectorOperatorRole permissions";

/// A policy of AWS's own catalog that grants the interface actions: the one AWS publishes
/// for a function Lambda attaches to a VPC, at the path it publishes it under.
const AWS_VPC_ACCESS_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AWSLambdaVPCAccessExecutionRole";

/// A policy of AWS's own catalog whose document this emulator does not hold, so an
/// attachment of it resolves to no document at all.
const AWS_POLICY_WITHOUT_A_HELD_DOCUMENT: &str = "arn:aws:iam::aws:policy/AWSCloudFormationFullAccess";

/// Attach the managed policy `policy_arn` — one of AWS's own — to the role `role_name`,
/// through IAM itself.
async fn attach(wired: &Wired, role_name: &str, policy_arn: &str) {
    wired
        .iam
        .attach_role_policy()
        .role_name(role_name)
        .policy_arn(policy_arn)
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!("setup: IAM must attach {policy_arn} to {role_name}: {error:?}")
        });
}

/// One row: the role a create names, and the refusal it earns (`None` when the create is
/// served).
struct Row {
    /// What the row is about, named in every assertion it makes.
    case: &'static str,
    /// The ARN of the role IAM minted for the row.
    operator_role: String,
    /// The whole sentence the create is refused with, or `None` for a served create.
    refusal: Option<&'static str>,
}

/// RULE: the permission half of the gate refuses only on a policy set this emulator read.
#[tokio::test]
async fn a_create_is_served_unless_a_read_policy_set_withholds_the_interface_actions() {
    let wired = Wired::new();
    let subnets = wired.subnets().await;
    assert!(
        !subnets.is_empty(),
        "setup: EC2 must answer for at least one subnet, got {subnets:?}"
    );
    let configuration = vpc_egress(&[&subnets[0]], &[], None, None);

    // A role IAM holds and reports no identity-based policy for: it grants nothing, so the
    // interface actions are withheld.
    let no_policy = wired
        .role("evidence-no-policy", "/", &trust(LAMBDA_PRINCIPAL), None)
        .await;

    // A role carrying one attachment, of a policy whose document is unheld: the grant
    // cannot be read, and the one that cannot be read could be the one that carries it.
    let unheld_document = wired
        .role("evidence-unheld", "/", &trust(LAMBDA_PRINCIPAL), None)
        .await;
    attach(
        &wired,
        "evidence-unheld",
        AWS_POLICY_WITHOUT_A_HELD_DOCUMENT,
    )
    .await;

    // The same unheld attachment BESIDE a readable policy that grants something else: part
    // of the set is unreadable, so the set decides nothing.
    let unheld_beside_readable = wired
        .role(
            "evidence-unheld-and-readable",
            "/",
            &trust(LAMBDA_PRINCIPAL),
            Some(allowing(&["ec2:DescribeSubnets"])),
        )
        .await;
    attach(
        &wired,
        "evidence-unheld-and-readable",
        AWS_POLICY_WITHOUT_A_HELD_DOCUMENT,
    )
    .await;

    // The three sets that DO grant the pair: inline, a customer-managed attachment, and a
    // policy of AWS's own catalog.
    let inline_grant = wired
        .role(
            "evidence-inline",
            "/",
            &trust(LAMBDA_PRINCIPAL),
            Some(allowing(&ENI_ACTIONS)),
        )
        .await;
    let customer_managed = wired
        .role("evidence-customer-managed", "/", &trust(LAMBDA_PRINCIPAL), None)
        .await;
    wired
        .attach_managed(
            "EvidenceEniOperations",
            "evidence-customer-managed",
            allowing(&ENI_ACTIONS),
        )
        .await;
    let aws_managed = wired
        .role("evidence-aws-managed", "/", &trust(LAMBDA_PRINCIPAL), None)
        .await;
    attach(&wired, "evidence-aws-managed", AWS_VPC_ACCESS_POLICY).await;

    // The three READ sets that withhold the pair.
    let other_action = wired
        .role(
            "evidence-other-action",
            "/",
            &trust(LAMBDA_PRINCIPAL),
            Some(allowing(&["ec2:DescribeNetworkInterfaces"])),
        )
        .await;
    let half_of_the_pair = wired
        .role(
            "evidence-half",
            "/",
            &trust(LAMBDA_PRINCIPAL),
            Some(allowing(&[ENI_ACTIONS[1]])),
        )
        .await;
    let denied = wired
        .role(
            "evidence-denied",
            "/",
            &trust(LAMBDA_PRINCIPAL),
            Some(json!({
                "Version": "2012-10-17",
                "Statement": [
                    { "Effect": "Allow", "Action": ENI_ACTIONS, "Resource": "*" },
                    { "Effect": "Deny", "Action": ENI_ACTIONS[0], "Resource": "*" },
                ],
            })),
        )
        .await;

    let rows = [
        Row {
            case: "a role IAM reports no identity-based policy for",
            operator_role: no_policy,
            refusal: Some(UNAUTHORIZED),
        },
        Row {
            case: "a role whose only attachment resolves to no document",
            operator_role: unheld_document,
            refusal: None,
        },
        Row {
            case: "a role carrying an unreadable attachment beside a readable policy",
            operator_role: unheld_beside_readable,
            refusal: None,
        },
        Row {
            case: "a role whose inline policy grants both interface actions",
            operator_role: inline_grant,
            refusal: None,
        },
        Row {
            case: "a role granted the pair through an attached customer-managed policy",
            operator_role: customer_managed,
            refusal: None,
        },
        Row {
            case: "a role granted the pair through a policy of AWS's own catalog",
            operator_role: aws_managed,
            refusal: None,
        },
        Row {
            case: "a role whose read policy set names another EC2 action",
            operator_role: other_action,
            refusal: Some(UNAUTHORIZED),
        },
        Row {
            case: "a role whose read policy set grants one of the two actions",
            operator_role: half_of_the_pair,
            refusal: Some(UNAUTHORIZED),
        },
        Row {
            case: "a role whose read grant an explicit Deny overrides",
            operator_role: denied,
            refusal: Some(UNAUTHORIZED),
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let name = format!("evidence-row-{index}");
        let answer = create(
            &wired.router,
            json!({
                "Name": name,
                "Configuration": configuration,
                "OperatorRole": row.operator_role,
            }),
        )
        .await;
        match row.refusal {
            Some(message) => {
                assert_refused(case, &answer, message);
                let fetched = get(&wired.router, &name).await;
                assert_eq!(
                    fetched.status, 404,
                    "case {case:?}: a refused create must persist no connector, got {} with \
                     {:?}",
                    fetched.status, fetched.body
                );
            }
            None => {
                assert_eq!(
                    answer.status, 202,
                    "case {case:?}: expected HTTP 202, got {} with {:?}",
                    answer.status, answer.body
                );
                assert_eq!(
                    text(&answer.body, "/State"),
                    "PENDING",
                    "case {case:?}: a created connector starts in PENDING, got {:?}",
                    at(&answer.body, "/State")
                );
                assert_eq!(
                    at(&answer.body, "/Version"),
                    json!(1),
                    "case {case:?}: a newly created connector starts at version 1, got {:?}",
                    at(&answer.body, "/Version")
                );
                let id = text(&answer.body, "/Id");
                assert!(
                    !id.is_empty(),
                    "case {case:?}: the create must report an Id, got {:?}",
                    answer.body
                );
                let arn = text(&answer.body, "/Arn");
                assert_eq!(
                    arn,
                    crate::network_connector_lifecycle::expected_arn(&id),
                    "case {case:?}: the Arn must name the Id this create minted, got {arn:?}"
                );
                assert_eq!(
                    text(&answer.body, "/VersionArn"),
                    format!("{arn}:1"),
                    "case {case:?}: the VersionArn must qualify the connector ARN, got {:?}",
                    at(&answer.body, "/VersionArn")
                );
                assert_eq!(
                    text(&answer.body, "/OperatorRole"),
                    row.operator_role,
                    "case {case:?}: the create must report the role it was handed, got {:?}",
                    at(&answer.body, "/OperatorRole")
                );
                // The round trip: a create that answered 202 minted a connector a later
                // caller reads back, carrying the same identity and the configuration the
                // request asked for.
                let fetched = get(&wired.router, &name).await;
                assert_eq!(
                    fetched.status, 200,
                    "case {case:?}: the connector must read back, got {} with {:?}",
                    fetched.status, fetched.body
                );
                assert_eq!(
                    text(&fetched.body, "/Id"),
                    id,
                    "case {case:?}: the read must report the Id the create minted, got {:?}",
                    at(&fetched.body, "/Id")
                );
                assert_eq!(
                    at(&fetched.body, "/Configuration"),
                    configuration,
                    "case {case:?}: the read must report the stored configuration, got {:?}",
                    at(&fetched.body, "/Configuration")
                );
                assert_eq!(
                    text(&fetched.body, "/OperatorRole"),
                    row.operator_role,
                    "case {case:?}: the read must report the stored role, got {:?}",
                    at(&fetched.body, "/OperatorRole")
                );
            }
        }
    }
}

/// RULE, on the update: the same gate decides the `OperatorRole` an update hands a
/// connector, so an update naming a role whose policy set this emulator could not read is
/// SERVED and appends the version it documents, while one naming a role whose read policy
/// set withholds the actions changes nothing.
#[tokio::test]
async fn an_update_follows_the_same_evidence_rule() {
    let wired = Wired::new();
    let subnets = wired.subnets().await;
    let configuration = vpc_egress(&[&subnets[0]], &[], None, None);
    let usable = wired.usable_role("update-evidence-operator").await;
    let unreadable = wired
        .role(
            "update-evidence-unreadable",
            "/",
            &trust(LAMBDA_PRINCIPAL),
            None,
        )
        .await;
    attach(
        &wired,
        "update-evidence-unreadable",
        AWS_POLICY_WITHOUT_A_HELD_DOCUMENT,
    )
    .await;
    let withholding = wired
        .role(
            "update-evidence-withholding",
            "/",
            &trust(LAMBDA_PRINCIPAL),
            Some(allowing(&["ec2:DescribeNetworkInterfaces"])),
        )
        .await;

    let created = create(
        &wired.router,
        json!({
            "Name": "evidence-updated",
            "Configuration": configuration,
            "OperatorRole": usable,
        }),
    )
    .await;
    assert_eq!(
        created.status, 202,
        "setup: the create must succeed, got {} with {:?}",
        created.status, created.body
    );
    crate::network_connector_lifecycle::provisioned(&wired.router, "evidence-updated").await;

    let served = crate::network_connector_lifecycle::update(
        &wired.router,
        "evidence-updated",
        json!({ "OperatorRole": unreadable }),
    )
    .await;
    assert_eq!(
        served.status, 202,
        "case {:?}: expected HTTP 202, got {} with {:?}",
        "an update handing the connector a role whose policy set could not be read",
        served.status,
        served.body
    );
    let fetched = crate::network_connector_lifecycle::update_settled(
        &wired.router,
        "evidence-updated",
    )
    .await;
    assert_eq!(
        text(&fetched.body, "/OperatorRole"),
        unreadable,
        "an accepted update must hand the connector the role it named, got {:?}",
        at(&fetched.body, "/OperatorRole")
    );
    assert_eq!(
        at(&fetched.body, "/LatestVersion"),
        json!(2),
        "an accepted update appends a version, got {:?}",
        at(&fetched.body, "/LatestVersion")
    );

    let refused = crate::network_connector_lifecycle::update(
        &wired.router,
        "evidence-updated",
        json!({ "OperatorRole": withholding }),
    )
    .await;
    assert_refused(
        "an update handing the connector a role whose read policy set withholds the actions",
        &refused,
        UNAUTHORIZED,
    );
    let after = get(&wired.router, "evidence-updated").await;
    assert_eq!(
        text(&after.body, "/OperatorRole"),
        unreadable,
        "a refused update must leave the previous OperatorRole standing, got {:?}",
        at(&after.body, "/OperatorRole")
    );
    assert_eq!(
        at(&after.body, "/LatestVersion"),
        json!(2),
        "a refused update appends no version, got {:?}",
        at(&after.body, "/LatestVersion")
    );
}
