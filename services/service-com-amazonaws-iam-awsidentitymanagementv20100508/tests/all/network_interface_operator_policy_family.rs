// SPDX-License-Identifier: CC0-1.0

//! The published grants a role that manages ELASTIC NETWORK INTERFACES on a caller's behalf
//! is provisioned with, read and attached out of AWS's own namespace
//! (`arn:aws:iam::aws:policy/...`).
//!
//! THE RULE UNDER TEST: a policy AWS publishes in that namespace exists in every account, so
//! every grant a client puts on such a role resolves by the ARN AWS publishes it at —
//! `GetPolicy` reports its identity, `GetPolicyVersion` serves the version that read names as
//! the default, and `AttachRolePolicy` puts it on a role, which then reports it. The document
//! that version carries is the grant itself, so it allows the interface calls the role is
//! published to make — which is what the catalog has to be right about: a grant the catalog is
//! missing is one no read can report and no role can be built to carry the permissions of, even
//! though the attachment of its ARN is served.
//!
//! The same resolution decides what can be READ: a friendly name the catalog carries names ONE
//! policy, so that name under any other published path, and a name the catalog carries no entry
//! for, is a read this emulator answers as an entity that does not exist. The ATTACHMENT is
//! decided one layer out, by the NAMESPACE: AWS publishes `arn:aws:iam::aws:policy/...`
//! continually and the catalog this crate carries is a SAMPLE of it rather than its membership,
//! so such an ARN names a policy AWS owns and the attach is served whatever the catalog holds —
//! the one refusal left being the path AWS RESERVES for service-linked roles, whose policies may
//! not be put on an identity at all (`unpublished_aws_managed_policy_arn.rs` spans that rule).
//!
//! The table spans what the rule generalises over: the ROLE each grant is published for (the
//! operator role of a Lambda network connector, a VPC-attached function's execution role, the
//! interface-management grant published on its own, and the grant of a function that consumes
//! a cluster inside its VPC), the PATH AWS files each under (the account root and
//! `/service-role/`), and the form of an ARN that names no policy.
//!
//! Every assertion drives a `MultiServiceRouter` holding this service over one shared
//! `InMemoryEngine`, so what is under test is the HTTP behaviour (status, awsQuery error code,
//! message, XML members) a client on the socket sees. The awsQuery harness is the one
//! `tests/all/user_lifecycle.rs` owns and the other suites in this crate share.

use serde_json::Value;
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_iam_awsidentitymanagementv20100508::state;

use crate::role_permissions_boundary::create_role;
use crate::user_lifecycle::{call, document_element, element, elements, error_code, router};

/// The path the roles of this suite are created at: the account root.
const ROLE_PATH: &str = "/";

/// The paths AWS publishes managed policies under, as the catalog carries them. SOURCE: the
/// `path` of the entries of `state::AWS_MANAGED_POLICIES`.
const PUBLISHED_PATHS: &[&str] = &["/", "/service-role/", "/aws-service-role/", "/job-function/"];

/// The one path among them whose policies may not be put on an identity at all: the path AWS
/// reserves for the policies only a service-linked role carries. SOURCE: the `path` of the
/// entries of `state::AWS_MANAGED_POLICIES` published there, and
/// `state::is_service_linked_role_path`.
const SERVICE_LINKED_ROLE_PATH: &str = "/aws-service-role/";

/// The two interface calls a role that manages a caller's elastic network interfaces makes.
///
/// SOURCE: the model documentation of the member that names such a role —
/// `smithy_query(query="doc", shape="CreateNetworkConnectorRequest", member="OperatorRole")`,
/// "this role must have permissions for `ec2:CreateNetworkInterface`,
/// `ec2:DeleteNetworkInterface`, and related describe operations".
const INTERFACE_ACTIONS: [&str; 2] = ["ec2:CreateNetworkInterface", "ec2:DeleteNetworkInterface"];

/// One published grant: the path AWS files it under and the friendly name it publishes it as,
/// which together are the ARN a client addresses it by.
struct PublishedGrant {
    /// The role this grant is published for, for the case label.
    role: &'static str,
    path: &'static str,
    policy_name: &'static str,
}

impl PublishedGrant {
    /// The ARN AWS publishes this grant at.
    fn arn(&self) -> String {
        format!("arn:aws:iam::aws:policy{}{}", self.path, self.policy_name)
    }

    /// The label every assertion about this row names.
    fn case(&self) -> String {
        format!("{} {} at {}", self.role, self.policy_name, self.path)
    }
}

/// The grants this suite walks.
///
/// SOURCE: the AWS Managed Policy Reference, which files each of these at the path named here,
/// and the documentation of the role each is published for. The first row is the operator role
/// of a Lambda Core network connector, which "Lambda assumes to manage elastic network
/// interfaces in your VPC"; the rest are grants no connector flow names, so the rule is
/// asserted away from the row it was added for as well as on it.
fn published_grants() -> Vec<PublishedGrant> {
    vec![
        PublishedGrant {
            role: "a network connector's operator role",
            path: "/",
            policy_name: "AWSLambdaNetworkConnectorOperatorPolicy",
        },
        PublishedGrant {
            role: "a VPC-attached function's execution role",
            path: "/service-role/",
            policy_name: "AWSLambdaVPCAccessExecutionRole",
        },
        PublishedGrant {
            role: "an interface-managing execution role",
            path: "/service-role/",
            policy_name: "AWSLambdaENIManagementAccess",
        },
        PublishedGrant {
            role: "a cluster-consuming function's execution role",
            path: "/service-role/",
            policy_name: "AWSLambdaMSKExecutionRole",
        },
    ]
}

/// IAM's `NoSuchEntityException` message for a READ of a policy it holds nothing under.
fn not_found(policy_arn: &str) -> String {
    format!("Policy {policy_arn} was not found.")
}

/// The policy ARNs `ListAttachedRolePolicies` reports for `role_name`.
async fn attached_arns(router: &MultiServiceRouter, role_name: &str) -> Vec<String> {
    let (status, body) = call(
        router,
        "ListAttachedRolePolicies",
        &[("RoleName", role_name)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {role_name:?}: ListAttachedRolePolicies must succeed, got {status}: {body}"
    );
    elements(&body, "PolicyArn")
}

/// Every action the document `document` allows, in the order it states them.
///
/// A grant is a document, so what it allows is read off the document the service served rather
/// than off the catalog: `Action` is a string or a list of them, under one statement or
/// several.
fn allowed_actions(case: &str, document: &str) -> Vec<String> {
    let parsed: Value = serde_json::from_str(document)
        .unwrap_or_else(|error| panic!("case {case:?}: the document must be JSON ({error}): {document}"));
    let statements = parsed["Statement"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the document must carry a Statement list: {document}"));
    let mut actions = Vec::new();
    for statement in statements {
        if statement["Effect"].as_str() != Some("Allow") {
            continue;
        }
        match &statement["Action"] {
            Value::String(action) => actions.push(action.clone()),
            Value::Array(listed) => actions.extend(
                listed
                    .iter()
                    .filter_map(|action| action.as_str().map(str::to_string)),
            ),
            other => panic!("case {case:?}: a statement's Action must be a string or a list, got {other:?}"),
        }
    }
    actions
}

/// RULE: every published grant resolves by the ARN AWS publishes it at — the catalog carries
/// it at that path under that name, `GetPolicy` reports the same identity, and
/// `GetPolicyVersion` serves the version the read named as the default, whose document allows
/// the interface calls the role is published to make.
#[tokio::test]
async fn every_published_interface_grant_resolves_by_its_arn() {
    let router = router();
    let rows = published_grants();
    assert!(
        rows.len() >= 2,
        "the table must span more than one grant, got {}",
        rows.len()
    );

    for grant in &rows {
        let case = grant.case();
        let arn = grant.arn();

        // MEMBERSHIP first: the catalog is the one resolution of this namespace, so an entry
        // it does not carry is a policy no reader and no attachment can resolve.
        let Some(entry) = state::aws_managed_policy(&arn) else {
            panic!(
                "case {case:?}: the catalog must carry the policy AWS publishes at {arn:?}, \
                 which a client cannot provision this role without"
            );
        };
        assert_eq!(
            entry.path, grant.path,
            "case {case:?}: expected the path AWS publishes it at, got {:?}",
            entry.path
        );
        assert_eq!(
            entry.policy_name, grant.policy_name,
            "case {case:?}: expected the name AWS publishes it as, got {:?}",
            entry.policy_name
        );
        // A friendly name identifies ONE policy in AWS's namespace, so the name alone says
        // which policy an ARN means — and it resolves to this very entry.
        assert_eq!(
            state::aws_managed_policy_named(grant.policy_name).map(|named| named.arn()),
            Some(arn.clone()),
            "case {case:?}: the friendly name must name this one policy"
        );

        let (status, body) = call(&router, "GetPolicy", &[("PolicyArn", arn.as_str())]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetPolicy must serve a published policy, got {status}: {body}"
        );
        for (tag, expected) in [
            ("Arn", arn.clone()),
            ("Path", grant.path.to_string()),
            ("PolicyName", grant.policy_name.to_string()),
            ("PolicyId", entry.policy_id.to_string()),
            ("IsAttachable", entry.is_attachable.to_string()),
        ] {
            let reported = element(&body, tag);
            assert_eq!(
                reported, expected,
                "case {case:?}: expected <{tag}> {expected:?}, got {reported:?}: {body}"
            );
        }

        // The version the read names as the default is the one a client can fetch, and the
        // document it carries is the grant.
        let default_version = element(&body, "DefaultVersionId");
        assert_eq!(
            default_version, entry.default_version_id,
            "case {case:?}: expected the version the catalog publishes, got {default_version:?}"
        );
        let (status, body) = call(
            &router,
            "GetPolicyVersion",
            &[
                ("PolicyArn", arn.as_str()),
                ("VersionId", default_version.as_str()),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetPolicyVersion must serve the default version, got {status}: \
             {body}"
        );
        assert_eq!(
            element(&body, "IsDefaultVersion"),
            "true",
            "case {case:?}: the version the read named is the default one: {body}"
        );
        // The document is reported percent-encoded, which the harness decodes with the
        // runtime's own decoder.
        let document = document_element(&body, "Document");
        let allowed = allowed_actions(&case, &document);
        for action in INTERFACE_ACTIONS {
            assert!(
                allowed.iter().any(|granted| granted == action),
                "case {case:?}: the grant published for this role must allow {action:?}, got \
                 {allowed:?}"
            );
        }
    }
}

/// RULE: a published grant a client provisions a role WITH goes onto that role by its ARN, is
/// reported as attached afterwards, and comes off again — so the attachment is held state and
/// not a reading of the request.
#[tokio::test]
async fn a_published_interface_grant_goes_onto_the_role_it_provisions() {
    let router = router();

    for (index, grant) in published_grants().iter().enumerate() {
        let case = grant.case();
        let arn = grant.arn();
        // One role per row, so what a row observes is its own attachment and no other's.
        let role_name = format!("interface-operator-role-{index}");
        create_role(&router, &role_name, ROLE_PATH).await;

        let (status, body) = call(
            &router,
            "AttachRolePolicy",
            &[("RoleName", role_name.as_str()), ("PolicyArn", arn.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: attaching a published grant must succeed, got {status}: {body}"
        );
        let attached = attached_arns(&router, &role_name).await;
        assert_eq!(
            attached,
            vec![arn.clone()],
            "case {case:?}: the role must report the attachment it was given, got {attached:?}"
        );

        let (status, body) = call(
            &router,
            "DetachRolePolicy",
            &[("RoleName", role_name.as_str()), ("PolicyArn", arn.as_str())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DetachRolePolicy must succeed, got {status}: {body}"
        );
        let attached = attached_arns(&router, &role_name).await;
        assert!(
            attached.is_empty(),
            "case {case:?}: the detach must leave the role carrying nothing, got {attached:?}"
        );
    }
}

/// RULE: the ARN a READ resolves is the published one and nothing looser — a grant's friendly
/// name under any OTHER published path, and a name the catalog carries no entry for, have no
/// metadata to report — while the ATTACH of such an ARN is still served, because AWS's
/// namespace is AWS's to publish and the catalog is a sample of it. The one attach refused is
/// an ARN under the path AWS reserves for service-linked roles.
#[tokio::test]
async fn a_name_outside_its_published_arn_names_no_interface_grant() {
    let router = router();

    for (ordinal, grant) in published_grants().into_iter().enumerate() {
        // One role per grant, so the attachments the rows below earn stay inside the
        // quota a role's managed policies are bounded by.
        let role_name = format!("interface-operator-unresolved-{ordinal}");
        create_role(&router, &role_name, ROLE_PATH).await;

        // Every path AWS publishes policies at EXCEPT the one this grant is published at,
        // plus two spellings of its name the catalog carries no entry for at its own path.
        let mut unresolved: Vec<(String, String)> = PUBLISHED_PATHS
            .iter()
            .filter(|path| **path != grant.path)
            .map(|path| {
                (
                    format!("{} at {path}", grant.case()),
                    format!("arn:aws:iam::aws:policy{path}{}", grant.policy_name),
                )
            })
            .collect();
        unresolved.push((
            format!("{} with a suffix", grant.case()),
            format!("{}2", grant.arn()),
        ));
        unresolved.push((
            format!("{} without its last character", grant.case()),
            grant.arn()[..grant.arn().len() - 1].to_string(),
        ));

        // The ARNs the attachments below put on the role, in the order they were put
        // there: every row but the one AWS reserves for a service-linked role.
        let mut attached_by_the_rows: Vec<String> = Vec::new();

        for (case, arn) in unresolved {
            assert!(
                state::aws_managed_policy(&arn).is_none(),
                "case {case:?}: the row must name no catalog entry, got {arn:?}"
            );

            let (status, body) = call(&router, "GetPolicy", &[("PolicyArn", arn.as_str())]).await;
            assert_eq!(
                status, 404,
                "case {case:?}: a read of an unpublished ARN must answer 404, got {status}: \
                 {body}"
            );
            assert_eq!(
                error_code(&body),
                "NoSuchEntity",
                "case {case:?}: expected NoSuchEntity, got {:?}: {body}",
                error_code(&body)
            );
            assert_eq!(
                element(&body, "Message"),
                not_found(&arn),
                "case {case:?}: expected the read's own sentence, got {:?}",
                element(&body, "Message")
            );

            // The ATTACHMENT is decided by the namespace rather than by the catalog: an
            // ARN of AWS's own namespace names a policy AWS owns whatever this emulator
            // carries of that namespace, so the attach is served — the one refusal left
            // being the path AWS RESERVES for service-linked roles, whose policies may not
            // be put on an identity at all (`unpublished_aws_managed_policy_arn.rs` is the
            // suite that spans that rule).
            let reserved = arn.contains(SERVICE_LINKED_ROLE_PATH);
            let (status, body) = call(
                &router,
                "AttachRolePolicy",
                &[("RoleName", role_name.as_str()), ("PolicyArn", arn.as_str())],
            )
            .await;
            if reserved {
                assert_eq!(
                    status, 400,
                    "case {case:?}: a policy of the path AWS reserves may not be put on an \
                     identity, got {status}: {body}"
                );
                assert_eq!(
                    error_code(&body),
                    "PolicyNotAttachable",
                    "case {case:?}: expected PolicyNotAttachable, got {:?}: {body}",
                    error_code(&body)
                );
                continue;
            }
            assert_eq!(
                status, 200,
                "case {case:?}: an ARN of AWS's namespace names a policy AWS owns, so the \
                 attach is served, got {status}: {body}"
            );
            attached_by_the_rows.push(arn);
        }

        // What the served attachments recorded is what the role reports, and the refused
        // one recorded nothing.
        let mut attached = attached_arns(&router, &role_name).await;
        attached.sort();
        let mut expected = attached_by_the_rows.clone();
        expected.sort();
        assert_eq!(
            attached, expected,
            "case {:?}: the role must report exactly the attachments the served calls \
             recorded, got {attached:?}",
            grant.case()
        );
    }
}
