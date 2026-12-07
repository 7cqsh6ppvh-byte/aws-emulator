// SPDX-License-Identifier: CC0-1.0

//! The service principals whose service-linked role IAM MINTS, end to end over the awsQuery
//! wire.
//!
//! The rule under test: **IAM mints a service-linked role for every AWS service principal
//! that has registered one, under the name that service publishes for it, so
//! `CreateServiceLinkedRole` naming such a principal is SERVED and the stored record reads
//! back under the published name; a second create of that same name is refused with AWS's
//! taken-name sentence, which names the role from state.** `AWSServiceName` is "the service
//! principal for the Amazon Web Services service to which this role is attached … To find
//! the exact service principal for your service-linked role, see Amazon Web Services
//! services that work with IAM … Look for the services that have Yes in the Service-Linked
//! Role column" (`smithy_query(query="doc", shape="CreateServiceLinkedRoleRequest",
//! member="AWSServiceName")`), and a `CustomSuffix` "is combined with the service-provided
//! prefix to form the complete role name" — so for a service in that column the create
//! answers 200, and for a NAME already taken the refusal is the operation's
//! `InvalidInputException` (HTTP 400, awsQuery code `InvalidInput`) with AWS's sentence for
//! a taken service role name.
//!
//! The rows below are service principals whose role THIS repository's own services name —
//! the role a client of each of those services establishes before its first call — so a row
//! that stops being served is a bootstrap that stops working. They span what the rule
//! generalises over: a one-word all-lower-case label whose published name is the service's
//! name in mixed case, a hyphenated label, a label whose published name re-capitalises it,
//! a label the published name spells out in full, the ASCII case the request spells the
//! principal in, whether a `CustomSuffix` or a `Description` comes with it, and — for the
//! refused side — a value no service publishes a role for at all.
//!
//! `tests/all/service_linked_role_registry.rs` is the suite for WHICH values are served
//! versus refused, `tests/all/service_linked_role_published_names.rs` for the naming rule
//! over the whole catalog, and `tests/all/service_provisioned_roles.rs` for the record a
//! service keeps provisioned. This suite is the one that pins the catalog's rows for the
//! services whose own crates in this repository name their role.
//!
//! The awsQuery harness (router, call, element) is the one `tests/all/user_lifecycle.rs`
//! owns, so every suite in this crate builds and reads a request the same way.

use service_com_amazonaws_iam_awsidentitymanagementv20100508::state::PUBLISHED_SERVICE_LINKED_ROLE_NAMES;

use crate::user_lifecycle::{account_id, call, element, elements, error_code, router};

/// The path IAM reserves for service-linked roles.
const SERVICE_LINKED_ROLE_PATH: &str = "/aws-service-role/";

/// One row: a service principal, the role name AWS publishes for that service, the role
/// name the create therefore files the role under, and what else the create carries.
///
/// Both names are written out rather than one recomputed from the other, so the row pins
/// the catalog's entry AND the naming the create applies to it.
struct Case {
    case: &'static str,
    service_principal: &'static str,
    published_role_name: &'static str,
    expected_role_name: &'static str,
    custom_suffix: Option<&'static str>,
    description: Option<&'static str>,
}

/// Service principals whose service-linked role is named by the service's own surface in
/// this repository, with the name that service publishes.
///
/// Source: the "Using service-linked roles for <service>" page of each service's own user
/// guide — the same documentation `src/state.rs`'s `PUBLISHED_SERVICE_LINKED_ROLE_NAMES`
/// cites — each corroborated by the named crate in this checkout:
///
/// * `networkmonitor` — Amazon CloudWatch Network Monitor, whose monitors
///   (service-com-amazonaws-networkmonitor-networkmonitor) a client establishes this role
///   for before creating one.
/// * `connect-campaigns` — the ARN
///   service-com-amazonaws-connectcampaigns-amazonconnectcampaignservice `src/state.rs`
///   reports for an instance's service-linked role.
/// * `imagebuilder` — service-com-amazonaws-imagebuilder-imagebuilder
///   `src/state/image_build_run.rs`, the role `CreateImage` runs a build under when the
///   request names none.
/// * `iottwinmaker` — service-com-amazonaws-iottwinmaker-awsiottwinmaker `src/state.rs`.
/// * `ram` — service-com-amazonaws-ram-amazonresourcesharing
///   `src/ops/enable_sharing_with_aws_organization.rs`: "creates a service-linked role
///   called AWSServiceRoleForResourceAccessManager".
/// * `transfer` — service-com-amazonaws-transfer-transferservice
///   `src/ops/import_host_key.rs`: a key policy "must allow the AWSServiceRoleForTransfer".
const CASES: &[Case] = &[
    Case {
        case: "a one-word label whose published name is the feature's name in mixed case",
        service_principal: "networkmonitor.amazonaws.com",
        published_role_name: "AWSServiceRoleForNetworkMonitor",
        expected_role_name: "AWSServiceRoleForNetworkMonitor",
        custom_suffix: None,
        description: None,
    },
    Case {
        case: "the same principal spelled in upper case, with a description",
        service_principal: "NETWORKMONITOR.AMAZONAWS.COM",
        published_role_name: "AWSServiceRoleForNetworkMonitor",
        expected_role_name: "AWSServiceRoleForNetworkMonitor",
        custom_suffix: None,
        description: Some("Allows CloudWatch Network Monitor to publish probe metrics"),
    },
    Case {
        case: "a hyphenated label whose published name drops the hyphen",
        service_principal: "connect-campaigns.amazonaws.com",
        published_role_name: "AWSServiceRoleForAmazonConnectCampaigns",
        expected_role_name: "AWSServiceRoleForAmazonConnectCampaigns",
        custom_suffix: None,
        description: None,
    },
    Case {
        case: "a one-word label whose published name re-capitalises it",
        service_principal: "imagebuilder.amazonaws.com",
        published_role_name: "AWSServiceRoleForImageBuilder",
        expected_role_name: "AWSServiceRoleForImageBuilder",
        custom_suffix: None,
        description: None,
    },
    Case {
        case: "a label whose published name carries an acronym's own capitalisation",
        service_principal: "iottwinmaker.amazonaws.com",
        published_role_name: "AWSServiceRoleForIoTTwinMaker",
        expected_role_name: "AWSServiceRoleForIoTTwinMaker",
        custom_suffix: None,
        description: None,
    },
    Case {
        case: "a label the published name spells out in full, with a custom suffix",
        service_principal: "ram.amazonaws.com",
        published_role_name: "AWSServiceRoleForResourceAccessManager",
        expected_role_name: "AWSServiceRoleForResourceAccessManager_shared",
        custom_suffix: Some("shared"),
        description: None,
    },
    Case {
        case: "a label the published name carries as written",
        service_principal: "transfer.amazonaws.com",
        published_role_name: "AWSServiceRoleForTransfer",
        expected_role_name: "AWSServiceRoleForTransfer",
        custom_suffix: None,
        description: Some("Allows Transfer Family to reach the keys a server uses"),
    },
];

/// A value no service publishes a service-linked role for: an AWS service that acts through
/// a role the customer creates (AWS Elemental MediaConvert), paired with the name a
/// mechanical transformation of it would produce.
const UNPUBLISHED: (&str, &str) = ("mediaconvert.amazonaws.com", "AWSServiceRoleForMediaconvert");

/// The sentence AWS refuses a create whose service role name is already taken with: fixed
/// text apart from the role name, which comes from the account's own state. Written out here
/// rather than taken from the service under test, so the suite asserts AWS's text.
fn taken_service_role_name(role_name: &str) -> String {
    format!(
        "Service role name {role_name} has been taken in this account, please try a \
         different suffix."
    )
}

/// The form parameters one row's create is driven with.
fn create_params(case: &Case) -> Vec<(&'static str, &'static str)> {
    let mut params = vec![("AWSServiceName", case.service_principal)];
    if let Some(suffix) = case.custom_suffix {
        params.push(("CustomSuffix", suffix));
    }
    if let Some(description) = case.description {
        params.push(("Description", description));
    }
    params
}

/// The role names the account reports under the reserved path of `service_principal`.
async fn roles_linked_to(
    router: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    service_principal: &str,
) -> Vec<String> {
    let prefix = format!("{SERVICE_LINKED_ROLE_PATH}{service_principal}/");
    let (status, listed) = call(router, "ListRoles", &[("PathPrefix", prefix.as_str())]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the listing must be served, got {status}: {listed}"
    );
    elements(&listed, "RoleName")
}

/// RULE: a service principal that has registered a service-linked role is SERVED — the
/// create answers 200 with the name AWS publishes for that service (plus `_<CustomSuffix>`
/// when one is supplied), filed under the reserved path of the principal as the request
/// spelled it, with the ARN of that path and name and a trust policy naming that principal —
/// and the STORED record is what a later read of the name answers with.
#[tokio::test]
async fn a_catalogued_service_principal_is_served_and_reads_back() {
    for row in CASES {
        let case = row.case;
        // The row is the catalog's own row, matched the way IAM matches a principal: a row
        // this suite writes out that the service does not carry is a registry gap, which is
        // what this asserts first.
        assert!(
            PUBLISHED_SERVICE_LINKED_ROLE_NAMES.iter().any(|(principal, name)| {
                principal.eq_ignore_ascii_case(row.service_principal)
                    && *name == row.published_role_name
            }),
            "case {case:?}: expected the registry to publish {:?} for {:?}",
            row.published_role_name,
            row.service_principal
        );

        // One account per row: the rows are independent services.
        let router = router();
        let (status, created) = call(&router, "CreateServiceLinkedRole", &create_params(row)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the create for {:?} to be served, got {status}: {created}",
            row.service_principal
        );
        assert_eq!(
            element(&created, "RoleName"),
            row.expected_role_name,
            "case {case:?}: expected the role name {:?}, got {:?}",
            row.expected_role_name,
            element(&created, "RoleName")
        );
        let expected_path = format!("{SERVICE_LINKED_ROLE_PATH}{}/", row.service_principal);
        assert_eq!(
            element(&created, "Path"),
            expected_path,
            "case {case:?}: expected the reserved path {expected_path:?}, got {:?}",
            element(&created, "Path")
        );
        let expected_arn = format!(
            "arn:aws:iam::{}:role{expected_path}{}",
            account_id(),
            row.expected_role_name
        );
        assert_eq!(
            element(&created, "Arn"),
            expected_arn,
            "case {case:?}: expected the ARN {expected_arn:?}, got {:?}",
            element(&created, "Arn")
        );

        // The trust policy is the role's link to its service: the one statement that lets
        // THAT principal assume it.
        let policy = crate::user_lifecycle::document_element(&created, "AssumeRolePolicyDocument");
        let document: serde_json::Value = serde_json::from_str(&policy)
            .unwrap_or_else(|error| panic!("case {case:?}: {error} in {policy:?}"));
        crate::service_linked_roles::assert_trusts_the_service(
            case,
            &document["Statement"][0],
            row.service_principal,
        );

        // A `Description` is reported when the request supplied one and by neither call when
        // it did not.
        match row.description {
            Some(description) => assert_eq!(
                element(&created, "Description"),
                description,
                "case {case:?}: expected the supplied Description, got {:?}",
                element(&created, "Description")
            ),
            None => assert!(
                elements(&created, "Description").is_empty(),
                "case {case:?}: expected no Description, got {:?}",
                elements(&created, "Description")
            ),
        }

        // The round trip a documented bootstrap makes: create the role, then confirm it by
        // the name AWS publishes.
        let (status, fetched) = call(
            &router,
            "GetRole",
            &[("RoleName", row.expected_role_name)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetRole on {:?} to be served, got {status}: {fetched}",
            row.expected_role_name
        );
        for member in ["RoleName", "Path", "RoleId", "Arn", "CreateDate"] {
            assert_eq!(
                element(&fetched, member),
                element(&created, member),
                "case {case:?}: expected GetRole to return the stored {member}, got {:?}",
                element(&fetched, member)
            );
        }
        assert_eq!(
            elements(&fetched, "Description"),
            elements(&created, "Description"),
            "case {case:?}: expected GetRole to return the stored Description, got {:?}",
            elements(&fetched, "Description")
        );

        let listed = roles_linked_to(&router, case, row.service_principal).await;
        assert_eq!(
            listed,
            vec![row.expected_role_name.to_string()],
            "case {case:?}: expected exactly the created role under {expected_path:?}, \
             got {listed:?}"
        );
    }
}

/// RULE: a service role name is taken only once in an account, so a second create of the
/// same name is refused with the operation's `InvalidInput` (HTTP 400) and AWS's taken-name
/// sentence naming the role from state, and the role already established is left exactly as
/// it was — the invariant a flow that establishes its role before every run depends on.
#[tokio::test]
async fn a_second_create_of_one_catalogued_name_is_refused_with_aws_taken_name_sentence() {
    for row in CASES {
        let case = row.case;
        let router = router();

        let (status, created) = call(&router, "CreateServiceLinkedRole", &create_params(row)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the first create to be served, got {status}: {created}"
        );
        let established = element(&created, "RoleId");

        // Rows: the identical request, and one differing only in the ASCII case of the
        // principal — which resolves the same published name, and IAM entity names "are not
        // distinguished by case".
        for repeat in [
            row.service_principal.to_string(),
            row.service_principal.to_ascii_uppercase(),
        ] {
            let mut params: Vec<(&str, &str)> = create_params(row);
            params[0] = ("AWSServiceName", repeat.as_str());

            let (status, body) = call(&router, "CreateServiceLinkedRole", &params).await;
            assert_eq!(
                status, 400,
                "case {case:?}/{repeat:?}: expected the repeat to be refused 400, \
                 got {status}: {body}"
            );
            assert_eq!(
                error_code(&body),
                "InvalidInput",
                "case {case:?}/{repeat:?}: expected the error code InvalidInput, got {:?}",
                error_code(&body)
            );
            let expected = taken_service_role_name(row.expected_role_name);
            assert_eq!(
                element(&body, "Message"),
                expected,
                "case {case:?}/{repeat:?}: expected the message {expected:?}, got {:?}",
                element(&body, "Message")
            );
        }

        let (status, fetched) = call(
            &router,
            "GetRole",
            &[("RoleName", row.expected_role_name)],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the established role to still be served, \
             got {status}: {fetched}"
        );
        assert_eq!(
            element(&fetched, "RoleId"),
            established,
            "case {case:?}: expected the established role {established:?} unchanged, got {:?}",
            element(&fetched, "RoleId")
        );
        let listed = roles_linked_to(&router, case, row.service_principal).await;
        assert_eq!(
            listed,
            vec![row.expected_role_name.to_string()],
            "case {case:?}: expected exactly the established role under the reserved path, \
             got {listed:?}"
        );
    }
}

/// RULE, the other side of it: a value no service publishes a service-linked role for is
/// still refused and still writes nothing, so serving the catalogued principals above did
/// not widen what the create accepts.
#[tokio::test]
async fn a_value_no_service_publishes_a_role_for_is_still_refused() {
    let (unpublished_principal, derived_name) = UNPUBLISHED;
    assert!(
        PUBLISHED_SERVICE_LINKED_ROLE_NAMES
            .iter()
            .all(|(principal, _)| !principal.eq_ignore_ascii_case(unpublished_principal)),
        "case {unpublished_principal:?}: this case is only meaningful for a principal the \
         catalog does not carry"
    );

    let router = router();
    let (status, body) = call(
        &router,
        "CreateServiceLinkedRole",
        &[("AWSServiceName", unpublished_principal)],
    )
    .await;
    assert_ne!(
        status, 200,
        "case {unpublished_principal:?}: expected the create to be refused, got {status}: {body}"
    );
    let (status, body) = call(&router, "GetRole", &[("RoleName", derived_name)]).await;
    assert_eq!(
        status, 404,
        "case {unpublished_principal:?}: a refused create filed {derived_name:?} anyway, \
         got {status}: {body}"
    );
    assert_eq!(
        error_code(&body),
        "NoSuchEntity",
        "case {unpublished_principal:?}: expected NoSuchEntity for {derived_name:?}, got {:?}",
        error_code(&body)
    );
    let listed = roles_linked_to(&router, unpublished_principal, unpublished_principal).await;
    assert!(
        listed.is_empty(),
        "case {unpublished_principal:?}: expected nothing under the reserved path of a \
         principal no service publishes a role for, got {listed:?}"
    );
}
