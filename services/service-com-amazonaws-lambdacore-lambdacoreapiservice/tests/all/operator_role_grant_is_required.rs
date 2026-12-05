// SPDX-License-Identifier: CC0-1.0

//! A role Lambda CAN assume still has to GRANT the interface operations.
//!
//! RULE under test: `OperatorRole` is "the ARN of the IAM role that Lambda assumes to manage
//! elastic network interfaces in your VPC", and that role "must have permissions for
//! ec2:CreateNetworkInterface, ec2:DeleteNetworkInterface, and related describe operations".
//! An IAM policy set grants only what one of its statements allows, so the identity-based
//! policy set IAM reports for a role it HOLDS withholds those actions whenever none of its
//! statements allows them — a role carrying no identity-based policy AT ALL answers with the
//! empty set and withholds them too. A create naming such a role is refused with the modelled
//! `InvalidParameterValueException` (HTTP 400) stating that the EC2 call was unauthorized, and
//! it persists nothing: neither `GetNetworkConnector` nor `ListNetworkConnectors` reports a
//! connector under the refused name, so the name stays free.
//!
//! The rows span what the rule generalises over: HOW the role states its permissions (nothing
//! at all, an inline policy, a customer-managed attachment, a policy of AWS's own catalog, two
//! documents at once), WHAT the set states (no statement at all, a statement about another
//! service, the "related describe operations" without the pair, each half of the pair alone,
//! both halves split across two documents, a grant an explicit `Deny` overrides, a wildcard
//! that covers them), and whether the grant names the pair at all.
//!
//! IAM and EC2 are mounted beside this service on ONE engine (the shared
//! [`crate::referenced_resources::Wired`] harness), so every role, grant and subnet below is one
//! IAM or EC2 answered for, read back over the in-process callback this service resolves a role
//! through in production.

use serde_json::{json, Value};

use crate::network_connector_lifecycle::{at, create, get, list, listed_names, text, vpc_egress};
use crate::referenced_resources::{
    allowing, assert_refused, trust, Wired, ENI_ACTIONS, LAMBDA_PRINCIPAL,
};

/// The sentence a role whose read policy set withholds the interface actions is refused with.
const UNAUTHORIZED: &str = "Encountered unauthorized operation while calling EC2 due to \
                            invalid ConnectorOperatorRole permissions";

/// A policy of AWS's own catalog that grants the interface actions: the one AWS publishes for
/// a function Lambda attaches to a VPC, at the path it publishes it under.
const AWS_VPC_ACCESS_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AWSLambdaVPCAccessExecutionRole";

/// The describe operations `OperatorRole`'s documentation calls "related" to the pair: a role
/// carrying only these states permissions and still grants neither of the two actions the
/// documentation names outright.
///
/// SOURCE: `CreateNetworkConnectorRequest.OperatorRole`'s documentation, read with
/// `smithy_query(query="doc", shape="CreateNetworkConnectorRequest", member="OperatorRole")`.
const RELATED_DESCRIBES: [&str; 3] = [
    "ec2:DescribeNetworkInterfaces",
    "ec2:DescribeSubnets",
    "ec2:DescribeSecurityGroups",
];

/// A statement set carrying no statement at all, which is the document form of "this role
/// states permissions and allows nothing".
fn allowing_nothing() -> Value {
    json!({ "Version": "2012-10-17", "Statement": [] })
}

/// A statement set allowing `actions` and DENYING `denied`, so a readable grant is overridden.
fn allowing_but_denying(actions: &[&str], denied: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [
            { "Effect": "Allow", "Action": actions, "Resource": "*" },
            { "Effect": "Deny", "Action": denied, "Resource": "*" },
        ],
    })
}

/// How a row's role states its permissions.
enum Grant {
    /// IAM holds the role and reports no identity-based policy for it.
    Nothing,
    /// One inline policy carrying this document.
    Inline(Value),
    /// One customer-managed policy carrying this document, attached to the role.
    Managed(Value),
    /// An inline policy and a customer-managed attachment, so two documents decide together.
    InlineAndManaged(Value, Value),
    /// One policy of AWS's own catalog, attached by its published ARN.
    Published(&'static str),
}

/// One row: how the role states its permissions, and the refusal the create naming it earns.
struct Row {
    /// What the row is about, named in every assertion it makes.
    case: &'static str,
    /// How IAM holds this row's permissions.
    grant: Grant,
    /// The whole sentence the create is refused with, or `None` when the grant is sufficient.
    refusal: Option<&'static str>,
}

/// Mint the role a row names, through IAM itself, and answer the ARN IAM minted.
async fn role_for(wired: &Wired, index: usize, grant: &Grant) -> String {
    let name = format!("grant-row-{index}");
    let inline = match grant {
        Grant::Inline(document) | Grant::InlineAndManaged(document, _) => Some(document.clone()),
        Grant::Nothing | Grant::Managed(_) | Grant::Published(_) => None,
    };
    let arn = wired
        .role(&name, "/", &trust(LAMBDA_PRINCIPAL), inline)
        .await;
    match grant {
        Grant::Managed(document) | Grant::InlineAndManaged(_, document) => {
            wired
                .attach_managed(&format!("GrantRow{index}"), &name, document.clone())
                .await;
        }
        Grant::Published(policy_arn) => {
            wired
                .iam
                .attach_role_policy()
                .role_name(&name)
                .policy_arn(*policy_arn)
                .send()
                .await
                .unwrap_or_else(|error| {
                    panic!("setup: IAM must attach {policy_arn} to {name}: {error:?}")
                });
        }
        Grant::Nothing | Grant::Inline(_) => {}
    }
    arn
}

/// RULE: a role Lambda can assume is usable only where the policy set IAM reports for it
/// allows both interface actions; every other READ set — the empty one included — refuses the
/// create and leaves nothing behind.
#[tokio::test]
async fn a_create_is_refused_unless_the_read_policy_set_allows_the_interface_pair() {
    let wired = Wired::new();
    let subnets = wired.subnets().await;
    assert!(
        !subnets.is_empty(),
        "setup: EC2 must answer for at least one subnet, got {subnets:?}"
    );
    let configuration = vpc_egress(&[&subnets[0]], &[], Some("IPv4"), Some("MicroVm"));

    let rows = [
        Row {
            case: "a role IAM holds that carries no identity-based policy at all",
            grant: Grant::Nothing,
            refusal: Some(UNAUTHORIZED),
        },
        Row {
            case: "an inline policy carrying no statement",
            grant: Grant::Inline(allowing_nothing()),
            refusal: Some(UNAUTHORIZED),
        },
        Row {
            case: "an inline policy about another service entirely",
            grant: Grant::Inline(allowing(&["s3:GetObject"])),
            refusal: Some(UNAUTHORIZED),
        },
        Row {
            case: "an inline policy carrying only the related describe operations",
            grant: Grant::Inline(allowing(&RELATED_DESCRIBES)),
            refusal: Some(UNAUTHORIZED),
        },
        Row {
            case: "an attached customer-managed policy carrying only the create half",
            grant: Grant::Managed(allowing(&[ENI_ACTIONS[0]])),
            refusal: Some(UNAUTHORIZED),
        },
        Row {
            case: "an attached customer-managed policy carrying only the delete half",
            grant: Grant::Managed(allowing(&[ENI_ACTIONS[1]])),
            refusal: Some(UNAUTHORIZED),
        },
        Row {
            case: "a readable grant of the pair an explicit Deny of one half overrides",
            grant: Grant::Inline(allowing_but_denying(&ENI_ACTIONS, ENI_ACTIONS[1])),
            refusal: Some(UNAUTHORIZED),
        },
        Row {
            case: "an inline grant of the pair beside a managed Deny of one half",
            grant: Grant::InlineAndManaged(
                allowing(&ENI_ACTIONS),
                json!({
                    "Version": "2012-10-17",
                    "Statement": [
                        { "Effect": "Deny", "Action": ENI_ACTIONS[0], "Resource": "*" },
                    ],
                }),
            ),
            refusal: Some(UNAUTHORIZED),
        },
        Row {
            case: "an inline policy allowing both halves outright",
            grant: Grant::Inline(allowing(&ENI_ACTIONS)),
            refusal: None,
        },
        Row {
            case: "the two halves split across an inline policy and a managed attachment",
            grant: Grant::InlineAndManaged(
                allowing(&[ENI_ACTIONS[0]]),
                allowing(&[ENI_ACTIONS[1]]),
            ),
            refusal: None,
        },
        Row {
            case: "an inline policy whose wildcard covers every EC2 action",
            grant: Grant::Inline(allowing(&["ec2:*"])),
            refusal: None,
        },
        Row {
            case: "a policy of AWS's own catalog that carries the pair",
            grant: Grant::Published(AWS_VPC_ACCESS_POLICY),
            refusal: None,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let operator_role = role_for(&wired, index, &row.grant).await;
        let name = format!("grant-connector-{index}");
        let answer = create(
            &wired.router,
            json!({
                "Name": name,
                "Configuration": configuration,
                "OperatorRole": operator_role,
            }),
        )
        .await;

        match row.refusal {
            Some(message) => {
                assert_refused(case, &answer, message);
                // The refusal came before any state did: the connector is unreadable and
                // the catalog never held it, so the name it asked for is still free.
                let fetched = get(&wired.router, &name).await;
                assert_eq!(
                    fetched.status, 404,
                    "case {case:?}: a refused create must persist no connector, got {} with \
                     {:?}",
                    fetched.status, fetched.body
                );
                let catalog = list(&wired.router, "").await;
                assert_eq!(
                    catalog.status, 200,
                    "case {case:?}: the catalog must be readable, got {} with {:?}",
                    catalog.status, catalog.body
                );
                let listed = listed_names(&catalog);
                assert!(
                    !listed.contains(&name),
                    "case {case:?}: the catalog must report no connector named {name:?}, got \
                     {listed:?}"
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
                    text(&answer.body, "/OperatorRole"),
                    operator_role,
                    "case {case:?}: the create must report the role it was handed, got {:?}",
                    at(&answer.body, "/OperatorRole")
                );
                // The round trip: the connector the accepted create minted reads back under
                // the same identity and carries the configuration the request asked for.
                let fetched = get(&wired.router, &name).await;
                assert_eq!(
                    fetched.status, 200,
                    "case {case:?}: the connector must read back, got {} with {:?}",
                    fetched.status, fetched.body
                );
                assert_eq!(
                    text(&fetched.body, "/Id"),
                    text(&answer.body, "/Id"),
                    "case {case:?}: the read must report the Id the create minted, got {:?}",
                    at(&fetched.body, "/Id")
                );
                assert_eq!(
                    at(&fetched.body, "/Configuration"),
                    configuration,
                    "case {case:?}: the read must report the stored configuration, got {:?}",
                    at(&fetched.body, "/Configuration")
                );
                let listed = listed_names(&list(&wired.router, "").await);
                assert!(
                    listed.contains(&name),
                    "case {case:?}: the catalog must report the connector it minted, got \
                     {listed:?}"
                );
            }
        }
    }
}

/// RULE, on the name: a create refused on the operator role consumes nothing, so the very
/// same `Name` is taken afterwards by a create naming a role whose policy set allows the pair.
#[tokio::test]
async fn a_name_a_refused_create_asked_for_is_still_free() {
    let wired = Wired::new();
    let subnets = wired.subnets().await;
    let configuration = vpc_egress(&[&subnets[0]], &[], None, None);
    let without_permissions = wired
        .role("free-name-no-policy", "/", &trust(LAMBDA_PRINCIPAL), None)
        .await;
    let usable = wired.usable_role("free-name-usable").await;
    let name = "grant-name-reused";

    let refused = create(
        &wired.router,
        json!({
            "Name": name,
            "Configuration": configuration,
            "OperatorRole": without_permissions,
        }),
    )
    .await;
    assert_refused(
        "a create naming a role IAM reports no identity-based policy for",
        &refused,
        UNAUTHORIZED,
    );

    let accepted = create(
        &wired.router,
        json!({
            "Name": name,
            "Configuration": configuration,
            "OperatorRole": usable,
        }),
    )
    .await;
    assert_eq!(
        accepted.status, 202,
        "the name the refused create asked for must still be free, got {} with {:?}",
        accepted.status, accepted.body
    );
    assert_eq!(
        text(&accepted.body, "/OperatorRole"),
        usable,
        "the accepted create must report the role it was handed, got {:?}",
        at(&accepted.body, "/OperatorRole")
    );
    assert_eq!(
        listed_names(&list(&wired.router, "").await),
        vec![name.to_string()],
        "the catalog must hold exactly the connector the accepted create minted"
    );
}
