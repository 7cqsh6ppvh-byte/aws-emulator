// SPDX-License-Identifier: CC0-1.0

//! An `OperatorRole` whose permissions come out of AWS's OWN managed-policy namespace.
//!
//! RULE under test: the grant a connector's `OperatorRole` carries is resolved through the
//! same policy namespace as any other grant, so the policy AWS PUBLISHES for that role — in
//! `arn:aws:iam::aws:policy/...`, which exists in every account — attaches to the role by its
//! published ARN and its document is what decides the role: a role carrying a published grant
//! that allows the interface pair (`ec2:CreateNetworkInterface` and
//! `ec2:DeleteNetworkInterface`, the actions `OperatorRole` is documented to need) is accepted
//! and the connector reads back, while a role carrying a published grant that allows other
//! actions is refused with the modelled `InvalidParameterValueException`. An ARN in that
//! namespace naming no policy the catalog publishes names nothing at all: no document of it can
//! be read and its attachment is refused as an entity that does not exist, so no operator role
//! can be built to carry the grant it names.
//!
//! The rows span what the rule generalises over: WHICH policy AWS publishes (five grants
//! published for five different roles, so the rule is not a fact about the one this suite was
//! added for), the PATH AWS files it under (the account root and `/service-role/`), and
//! whether its document allows the interface pair.
//!
//! IAM and EC2 are mounted beside this service on ONE engine (the shared
//! [`crate::referenced_resources::Wired`] harness), so every attachment is one IAM performed
//! and every grant is read back over the in-process callback this service resolves a role
//! through in production.

use serde_json::json;

use crate::network_connector_lifecycle::{
    at, create, get, provisioned, text, vpc_egress, Answer,
};
use crate::referenced_resources::{assert_refused, trust, Wired, LAMBDA_PRINCIPAL};

/// The sentence a role whose read policy set withholds the interface actions is refused with.
const UNAUTHORIZED: &str = "Encountered unauthorized operation while calling EC2 due to \
                            invalid ConnectorOperatorRole permissions";

/// One row: a policy AWS publishes, and whether a role carrying it is a usable operator role.
struct Published {
    /// What the row is about, named in every assertion it makes.
    case: &'static str,
    /// The ARN AWS publishes the policy at, as a client addresses it.
    policy_arn: &'static str,
    /// The whole sentence the create is refused with, or `None` when the grant is sufficient.
    refusal: Option<&'static str>,
}

/// The published grants this suite walks.
///
/// SOURCE: the AWS Managed Policy Reference, and the documentation of the role each grant is
/// published for. The first row is the grant published for the operator role of a network
/// connector — the role "Lambda assumes to manage elastic network interfaces in your VPC" —
/// and the rest are grants published for other roles, two of which carry the interface pair
/// and two of which carry other actions entirely.
const ROWS: &[Published] = &[
    Published {
        case: "the grant published for a connector's operator role",
        policy_arn: "arn:aws:iam::aws:policy/AWSLambdaNetworkConnectorOperatorPolicy",
        refusal: None,
    },
    Published {
        case: "the interface-management grant published at the service-role path",
        policy_arn: "arn:aws:iam::aws:policy/service-role/AWSLambdaENIManagementAccess",
        refusal: None,
    },
    Published {
        case: "the grant published for a function that consumes a cluster in its VPC",
        policy_arn: "arn:aws:iam::aws:policy/service-role/AWSLambdaMSKExecutionRole",
        refusal: None,
    },
    Published {
        case: "the grant published for a basic execution role, which carries log writes only",
        policy_arn: "arn:aws:iam::aws:policy/service-role/AWSLambdaBasicExecutionRole",
        refusal: Some(UNAUTHORIZED),
    },
    Published {
        case: "a published grant carrying log and object writes at the account root",
        policy_arn: "arn:aws:iam::aws:policy/AWSLambdaExecute",
        refusal: Some(UNAUTHORIZED),
    },
];

/// Two ARNs in AWS's namespace the catalog publishes NO policy under: the operator grant's
/// name under the other published path, and its name without the suffix AWS publishes it with.
/// Neither names a policy, so neither can be read and neither can be put on a role.
const UNPUBLISHED: &[&str] = &[
    "arn:aws:iam::aws:policy/service-role/AWSLambdaNetworkConnectorOperatorPolicy",
    "arn:aws:iam::aws:policy/AWSLambdaNetworkConnectorOperator",
];

/// The `NoSuchEntityException` sentence IAM refuses an attachment of an ARN it resolves nothing
/// under with.
fn not_attachable(policy_arn: &str) -> String {
    format!("Policy {policy_arn} does not exist or is not attachable.")
}

/// The `NoSuchEntityException` sentence IAM refuses a READ of a policy it resolves nothing
/// under with — the read states the absence in its own words, not the attachment's.
fn not_found(policy_arn: &str) -> String {
    format!("Policy {policy_arn} was not found.")
}

/// Attach the published policy `policy_arn` to the role `role_name` through IAM itself,
/// asserting the attachment succeeded: a grant a client cannot attach is a role it cannot
/// build.
async fn attach_published(wired: &Wired, case: &str, role_name: &str, policy_arn: &str) {
    wired
        .iam
        .attach_role_policy()
        .role_name(role_name)
        .policy_arn(policy_arn)
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!(
                "case {case:?}: IAM must attach the published policy {policy_arn} to \
                 {role_name}, got {error:?}"
            )
        });
}

/// Assert the connector `name` reads back carrying `id` and the subnet the create asked for,
/// and that it converges on `ACTIVE` without anything bringing the transition forward.
async fn assert_reads_back(wired: &Wired, case: &str, name: &str, id: &str, subnet: &str) {
    let fetched = get(&wired.router, name).await;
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
        at(
            &fetched.body,
            "/Configuration/VpcEgressConfiguration/SubnetIds"
        ),
        json!([subnet]),
        "case {case:?}: the read must report the configuration the create stored, got {:?}",
        at(
            &fetched.body,
            "/Configuration/VpcEgressConfiguration/SubnetIds"
        )
    );
    let settled = provisioned(&wired.router, name).await;
    assert_eq!(
        text(&settled.body, "/State"),
        "ACTIVE",
        "case {case:?}: the documented poll must converge on ACTIVE, got {:?}",
        at(&settled.body, "/State")
    );
}

/// Assert a create that was refused left no connector behind.
async fn assert_nothing_stored(wired: &Wired, case: &str, name: &str) {
    let fetched = get(&wired.router, name).await;
    assert_eq!(
        fetched.status, 404,
        "case {case:?}: a refused create must persist no connector, got {} with {:?}",
        fetched.status, fetched.body
    );
}

/// RULE: a role carrying a grant AWS publishes is proved against that grant's document, so the
/// published operator grant makes the role usable and a published grant for another role does
/// not.
#[tokio::test]
async fn a_published_grant_on_the_operator_role_decides_the_create() {
    let wired = Wired::new();
    let subnets = wired.subnets().await;
    assert!(
        !subnets.is_empty(),
        "setup: EC2 must answer for at least one subnet, got {subnets:?}"
    );
    let subnet = subnets[0].clone();
    let configuration = vpc_egress(&[&subnet], &[], None, None);

    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        let role_name = format!("published-grant-role-{index}");
        let operator_role = wired
            .role(&role_name, "/", &trust(LAMBDA_PRINCIPAL), None)
            .await;
        attach_published(&wired, case, &role_name, row.policy_arn).await;

        let name = format!("published-grant-connector-{index}");
        let answer: Answer = create(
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
                assert_nothing_stored(&wired, case, &name).await;
            }
            None => {
                assert_eq!(
                    answer.status, 202,
                    "case {case:?}: a role carrying this published grant must be accepted, got \
                     {} with {:?}",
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
                let id = text(&answer.body, "/Id");
                assert!(
                    !id.is_empty(),
                    "case {case:?}: the create must report an Id, got {:?}",
                    answer.body
                );
                assert_reads_back(&wired, case, &name, &id, &subnet).await;
            }
        }
    }
}

/// RULE: an ARN in AWS's namespace the catalog publishes no policy under names nothing — for a
/// READ and for an ATTACHMENT alike — so no document of it can be read, the attachment that
/// would put it on an operator role is refused as an entity that does not exist, and the role
/// keeps carrying nothing.
#[tokio::test]
async fn an_unpublished_arn_cannot_be_put_on_an_operator_role() {
    let wired = Wired::new();
    let role_name = "published-grant-unresolved";
    wired
        .role(role_name, "/", &trust(LAMBDA_PRINCIPAL), None)
        .await;

    for policy_arn in UNPUBLISHED {
        // No document of it can be read, which is what the catalog decides.
        let error = wired
            .iam
            .get_policy()
            .policy_arn(*policy_arn)
            .send()
            .await
            .err()
            .unwrap_or_else(|| {
                panic!("case {policy_arn:?}: an ARN AWS publishes no policy under must not read")
            });
        let service_error = error.as_service_error();
        let code = service_error
            .and_then(::aws_sdk_iam::error::ProvideErrorMetadata::code)
            .unwrap_or_default();
        assert_eq!(
            code, "NoSuchEntity",
            "case {policy_arn:?}: expected NoSuchEntity from the read, got {code:?} with \
             {error:?}"
        );
        let message = service_error
            .and_then(::aws_sdk_iam::error::ProvideErrorMetadata::message)
            .unwrap_or_default();
        assert_eq!(
            message,
            not_found(policy_arn),
            "case {policy_arn:?}: expected the read's own sentence, got {message:?}"
        );

        // And the attachment resolves the ARN the same way, so no role can be built to carry
        // the grant such an ARN names.
        let error = wired
            .iam
            .attach_role_policy()
            .role_name(role_name)
            .policy_arn(*policy_arn)
            .send()
            .await
            .err()
            .unwrap_or_else(|| {
                panic!("case {policy_arn:?}: an ARN AWS publishes no policy under must not attach")
            });
        let service_error = error.as_service_error();
        let code = service_error
            .and_then(::aws_sdk_iam::error::ProvideErrorMetadata::code)
            .unwrap_or_default();
        assert_eq!(
            code, "NoSuchEntity",
            "case {policy_arn:?}: expected NoSuchEntity, got {code:?} with {error:?}"
        );
        let message = service_error
            .and_then(::aws_sdk_iam::error::ProvideErrorMetadata::message)
            .unwrap_or_default();
        assert_eq!(
            message,
            not_attachable(policy_arn),
            "case {policy_arn:?}: expected the attachment's own sentence, got {message:?}"
        );
    }

    let attached = wired
        .iam
        .list_attached_role_policies()
        .role_name(role_name)
        .send()
        .await
        .expect("IAM must report the role's attachments")
        .attached_policies()
        .iter()
        .filter_map(|policy| policy.policy_arn().map(str::to_string))
        .collect::<Vec<String>>();
    assert!(
        attached.is_empty(),
        "every attachment above was refused, so the role must carry nothing, got {attached:?}"
    );
}
