// SPDX-License-Identifier: CC0-1.0

//! An IN-PLACE update of an `AWS::ECR::Repository`: a deployment that states one of the
//! type's no-interruption properties differently reaches the Amazon ECR call that writes it
//! on a repository that already exists.
//!
//! The rule every case here holds the service to: **a stack update that states a property the
//! owning service can write on a resource that ALREADY exists is applied through that
//! service's own call** — so the resource keeps its identity (the same physical resource id,
//! and the same ARN and URI that registry publishes for it), the stack resource reports
//! `UPDATE_COMPLETE`, the stack reports `UPDATE_COMPLETE`, and a read taken from the owning
//! service answers what the template NOW declares. CloudFormation refuses nothing on this
//! path: a change it applied is never reported as a change it could not make.
//!
//! The rows differ along what that rule generalises over: WHICH property the second
//! deployment states differently — the repository's tag mutability (`PutImageTagMutability`),
//! its scanning configuration (`PutImageScanningConfiguration`) and its resource-based policy
//! (`SetRepositoryPolicy` / `DeleteRepositoryPolicy`) — which DIRECTION it moves the setting
//! in, and whether the new revision states the property at all: a revision that stops
//! declaring one puts the repository back to the registry's own documented default, or takes
//! a configuration a repository may carry none of off it.
//!
//! Everything goes over the wire each service speaks — awsQuery for CloudFormation,
//! awsJson1.1 for Amazon ECR — through the one router `harness.rs` builds, so what the cases
//! assert is what a client sees.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::provisioned_ecr_repository::{
    deploy_until_settled, repository, repository_policy, update_until_settled,
};
use crate::stack_lifecycle::{call, member, router, xml_text, ACCOUNT_ID};
use service_com_amazonaws_cloudformation_cloudformation::state::{resource_status, status};

/// The logical id every template of this suite declares its repository under.
const LOGICAL_ID: &str = "Repo";

/// The setting a repository goes back to when a deployment stops declaring
/// `ImageTagMutability`: "if this parameter is omitted, the default setting of MUTABLE will be
/// used which will allow image tags to be overwritten"
/// (`smithy_query(query="doc",shape="CreateRepositoryRequest",member="imageTagMutability")`).
const DEFAULT_IMAGE_TAG_MUTABILITY: &str = "MUTABLE";

/// What `scanOnPush` goes back to when a deployment stops declaring an
/// `ImageScanningConfiguration`: "if this parameter is not specified, it will default to false
/// and images will not be scanned"
/// (`smithy_query(query="doc",shape="ImageScanningConfiguration",member="scanOnPush")`).
const DEFAULT_SCAN_ON_PUSH: bool = false;

/// The error code Amazon ECR answers a policy read with for a repository that carries no
/// resource-based policy, which is the state a deployment that STOPS declaring one asks the
/// repository into.
const REPOSITORY_POLICY_NOT_FOUND: &str = "RepositoryPolicyNotFoundException";

/// A one-repository template: the properties a row declares, under the repository name the
/// case pins, as a client writes the template.
fn template(name: &str, properties: &Value) -> String {
    let mut declared = properties.clone();
    declared["RepositoryName"] = json!(name);
    json!({
        "Resources": {LOGICAL_ID: {
            "Type": "AWS::ECR::Repository",
            "Properties": declared,
        }},
    })
    .to_string()
}

/// The physical resource id and the resource status the stack reports for [`LOGICAL_ID`].
async fn stack_resource(
    case: &str,
    router: &MultiServiceRouter,
    stack: &str,
) -> (Option<String>, Option<String>) {
    let (code, body) = call(
        router,
        "DescribeStackResources",
        &[
            member("StackName", stack),
            member("LogicalResourceId", LOGICAL_ID),
        ],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: DescribeStackResources answered {code}: {body}"
    );
    (
        xml_text(&body, "PhysicalResourceId"),
        xml_text(&body, "ResourceStatus"),
    )
}

/// The identity Amazon ECR publishes for the repository `name` — the ARN and the URI every
/// client that pushes to or pulls from it addresses it by — which an in-place change must
/// leave exactly as it was.
async fn identity(router: &MultiServiceRouter, name: &str) -> (Option<String>, Option<String>) {
    let held = repository(router, name).await;
    let read = |member: &str| {
        held.as_ref()
            .and_then(|held| held.get(member))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    (read("repositoryArn"), read("repositoryUri"))
}

/// Deploy `first` as a new stack, then `second` over it, and answer the repository Amazon ECR
/// holds afterwards.
///
/// The rule's own invariants are asserted here, once for every row of every case below: both
/// deployments COMPLETE, the resource reports `UPDATE_COMPLETE` under the physical id it was
/// created with, and the repository's ARN and URI are the ones that registry published before
/// the update — so what each case is left to assert is the one SETTING its row changed.
async fn deployed_then_updated(
    case: &str,
    router: &MultiServiceRouter,
    stack: &str,
    name: &str,
    first: &Value,
    second: &Value,
) -> Value {
    let (settled, reason) =
        deploy_until_settled(case, router, stack, &template(name, first), &[]).await;
    assert_eq!(
        settled,
        status::CREATE_COMPLETE,
        "case {case:?}: expected the create to complete, got {settled:?} ({reason:?})"
    );
    let before = identity(router, name).await;
    assert!(
        before.0.is_some() && before.1.is_some(),
        "case {case:?}: expected Amazon ECR to hold {name:?} after the create, got {before:?}"
    );

    let (settled, reason) =
        update_until_settled(case, router, stack, &template(name, second), &[]).await;
    assert_eq!(
        settled,
        status::UPDATE_COMPLETE,
        "case {case:?}: expected the update to complete, got {settled:?} ({reason:?})"
    );
    let (physical, reported) = stack_resource(case, router, stack).await;
    assert_eq!(
        physical.as_deref(),
        Some(name),
        "case {case:?}: expected the update to keep the physical id {name:?}, got {physical:?}"
    );
    assert_eq!(
        reported.as_deref(),
        Some(resource_status::UPDATE_COMPLETE),
        "case {case:?}: expected the resource to report UPDATE_COMPLETE, got {reported:?}"
    );
    let after = identity(router, name).await;
    assert_eq!(
        after, before,
        "case {case:?}: expected the update to keep the repository's identity {before:?}, got \
         {after:?}"
    );
    repository(router, name)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: expected Amazon ECR to still hold {name:?}"))
}

/// RULE: a changed `ImageTagMutability` is applied to the repository the stack already has
/// through `PutImageTagMutability`, so `DescribeRepositories` reports the setting the template
/// now declares — and a revision that stops declaring it reports the registry's own default.
#[tokio::test]
async fn a_changed_tag_mutability_reaches_the_repository_the_stack_already_has() {
    // (case, the repository's name, the setting the create declares, the setting the update
    // declares, the setting Amazon ECR must then report)
    type TagMutabilityRow = (
        &'static str,
        &'static str,
        Option<&'static str>,
        Option<&'static str>,
        &'static str,
    );
    let rows: Vec<TagMutabilityRow> = vec![
        (
            "mutable tags made immutable",
            "cfn-hardened-tags",
            Some("MUTABLE"),
            Some("IMMUTABLE"),
            "IMMUTABLE",
        ),
        (
            "immutable tags made mutable again",
            "cfn-relaxed-tags",
            Some("IMMUTABLE"),
            Some("MUTABLE"),
            "MUTABLE",
        ),
        (
            "the setting declared by a repository created without one",
            "cfn-late-tag-setting",
            None,
            Some("IMMUTABLE"),
            "IMMUTABLE",
        ),
        (
            "the setting dropped by the update",
            "cfn-dropped-tag-setting",
            Some("IMMUTABLE"),
            None,
            DEFAULT_IMAGE_TAG_MUTABILITY,
        ),
    ];

    for (index, (case, name, created, updated, expected)) in rows.iter().enumerate() {
        let declaration = |setting: Option<&str>| match setting {
            Some(setting) => json!({"ImageTagMutability": setting}),
            None => json!({}),
        };
        let router = router();
        let stack = format!("ecr-tag-mutability-stack-{index}");
        let held = deployed_then_updated(
            case,
            &router,
            &stack,
            name,
            &declaration(*created),
            &declaration(*updated),
        )
        .await;
        let reported = held["imageTagMutability"].as_str();
        assert_eq!(
            reported,
            Some(*expected),
            "case {case:?}: expected {name} to report the tag mutability {expected:?} after the \
             update, got {reported:?}"
        );
    }
}

/// RULE: the same for a changed `ImageScanningConfiguration`, through
/// `PutImageScanningConfiguration` — the nested settings document of the type the owning
/// service writes with a call of its own.
#[tokio::test]
async fn a_changed_scanning_configuration_reaches_the_repository_the_stack_already_has() {
    // (case, the repository's name, the `ScanOnPush` the create declares, the one the update
    // declares, the flag Amazon ECR must then report)
    type ScanningRow = (
        &'static str,
        &'static str,
        Option<bool>,
        Option<bool>,
        bool,
    );
    let rows: Vec<ScanningRow> = vec![
        (
            "scan on push turned on",
            "cfn-scanned-on-push",
            Some(false),
            Some(true),
            true,
        ),
        (
            "scan on push turned off",
            "cfn-unscanned-again",
            Some(true),
            Some(false),
            false,
        ),
        (
            "the document declared by a repository created without one",
            "cfn-late-scanning",
            None,
            Some(true),
            true,
        ),
        (
            "the document dropped by the update",
            "cfn-dropped-scanning",
            Some(true),
            None,
            DEFAULT_SCAN_ON_PUSH,
        ),
    ];

    for (index, (case, name, created, updated, expected)) in rows.iter().enumerate() {
        let declaration = |scan_on_push: Option<bool>| match scan_on_push {
            Some(flag) => json!({"ImageScanningConfiguration": {"ScanOnPush": flag}}),
            None => json!({}),
        };
        let router = router();
        let stack = format!("ecr-scanning-stack-{index}");
        let held = deployed_then_updated(
            case,
            &router,
            &stack,
            name,
            &declaration(*created),
            &declaration(*updated),
        )
        .await;
        // Amazon ECR reports the configuration the repository CARRIES, and every row's update
        // writes one through `PutImageScanningConfiguration` — the flag the revision states, or
        // the registry's own default where it states none ([`DEFAULT_SCAN_ON_PUSH`]) — so the
        // member itself must be there, not merely absent-and-read-as-false.
        let reported = held["imageScanningConfiguration"]["scanOnPush"].as_bool();
        assert_eq!(
            reported,
            Some(*expected),
            "case {case:?}: expected {name} to report scanOnPush {expected:?} after the update, \
             got {reported:?} in {held}"
        );
    }
}

/// One resource-based policy document, as a template writes one: the statement granting
/// `action` to this account's root principal.
fn access_policy(action: &str) -> Value {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Sid": "AllowRead",
            "Effect": "Allow",
            "Principal": {"AWS": format!("arn:aws:iam::{ACCOUNT_ID}:root")},
            "Action": action,
        }],
    })
}

/// RULE: the same for a changed `RepositoryPolicyText`, through `SetRepositoryPolicy` for the
/// document the new declaration carries and `DeleteRepositoryPolicy` for a declaration that
/// stops carrying one — so `GetRepositoryPolicy` answers what the template now declares, and
/// answers that the repository carries none where the template no longer declares one.
#[tokio::test]
async fn a_changed_repository_policy_reaches_the_repository_the_stack_already_has() {
    let pull = access_policy("ecr:BatchGetImage");
    let describe = access_policy("ecr:DescribeImages");
    // (case, the repository's name, the policy the create declares, the policy the update
    // declares, the policy Amazon ECR must then hold)
    type PolicyRow = (
        &'static str,
        &'static str,
        Option<Value>,
        Option<Value>,
        Option<Value>,
    );
    let rows: Vec<PolicyRow> = vec![
        (
            "the document replaced by the update",
            "cfn-repolicied",
            Some(pull.clone()),
            Some(describe.clone()),
            Some(describe),
        ),
        (
            "a policy added by the update to a repository created without one",
            "cfn-late-policy",
            None,
            Some(pull.clone()),
            Some(pull.clone()),
        ),
        (
            "the policy dropped by the update",
            "cfn-unpoliced-repository",
            Some(pull),
            None,
            None,
        ),
    ];

    for (index, (case, name, created, updated, expected)) in rows.iter().enumerate() {
        let declaration = |policy: Option<&Value>| match policy {
            Some(policy) => json!({"RepositoryPolicyText": policy.clone()}),
            None => json!({}),
        };
        let router = router();
        let stack = format!("ecr-repository-policy-stack-{index}");
        deployed_then_updated(
            case,
            &router,
            &stack,
            name,
            &declaration(created.as_ref()),
            &declaration(updated.as_ref()),
        )
        .await;
        let held = repository_policy(&router, name).await;
        match expected {
            Some(policy) => assert_eq!(
                held.as_ref().ok(),
                Some(policy),
                "case {case:?}: expected {name} to hold the policy the update declares, got \
                 {held:?}"
            ),
            None => assert_eq!(
                held.as_ref().err().map(String::as_str),
                Some(REPOSITORY_POLICY_NOT_FOUND),
                "case {case:?}: expected the update to take the policy off {name}, got {held:?}"
            ),
        }
    }
}
