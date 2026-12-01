// SPDX-License-Identifier: CC0-1.0

//! WHICH revision's resource attributes decide the fate of a physical resource a stack update
//! stops recording, end to end over the awsQuery wire.
//!
//! RULE under test: **a resource attribute takes effect with the template that CARRIES it, so
//! what becomes of the old physical instance of a resource an update REPLACES is the
//! `UpdateReplacePolicy` of the declaration the update deploys — the value the revision before
//! it carried says what that earlier deployment would have done and governs nothing here — while
//! a resource the deployed template no longer declares at all has no declaration in it and is
//! governed by the `DeletionPolicy` of the last template that did declare it.**
//!
//! Without it a revision that ADDS `UpdateReplacePolicy: Retain` to the resource it is about to
//! rename — which is how a toolkit template that moves its own staging bucket keeps the bucket
//! its clients are still reading — destroys that resource instead of releasing it, and a
//! revision that DROPS the attribute keeps a resource the template no longer asks to be kept.
//!
//! The rows differ along what the rule generalises over: where the policy is declared (in the
//! revision in force only, in the deployed revision only, in both, in neither), which value it
//! names (`Retain` and `Delete`, `state::deletion_policy` carrying them), the resource type and
//! owning service whose create-only property the rename changes (`AWS::S3::Bucket`'s
//! `BucketName` in Amazon S3, `AWS::SSM::Parameter`'s `Name` in AWS Systems Manager), and
//! whether the replaced resource still holds content of its own, which is what makes its delete
//! refusable rather than merely unwanted. The second test covers the other half of the rule, a
//! resource the deployed template no longer declares, where the record in force is the only
//! declaration there is.
//!
//! Every assertion is a client's: the stack is read through `DescribeStacks` and
//! `DescribeStackEvents`, and the resources through the wire of the service that owns them.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_cloudformation_cloudformation::state::{
    deletion_policy, resource_status, status,
};

use crate::dynamic_references::ssm;
use crate::harness::{
    call, create_stack, member, router, settled_stack_status, xml_blocks, xml_text, REGION,
};
use crate::stack_resource_provisioning::s3;

/// The logical id the replaced resource is declared under in every revision below.
const LOGICAL_ID: &str = "Store";

/// The value the parameter rows declare, which a retained parameter still answers with after
/// the update that replaced it.
const PARAMETER_VALUE: &str = "the value the replaced parameter keeps";

/// The key an object is stored at in a bucket a row fills before the rename.
const HELD_KEY: &str = "held/object.bin";

/// The type whose create-only property a row's update changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `AWS::S3::Bucket`: `BucketName` is create-only, so a declaration naming another bucket
    /// asks for a different resource.
    Bucket,
    /// `AWS::SSM::Parameter`: `Name` is create-only the same way, on a second type owned by a
    /// second service.
    Parameter,
}

impl Kind {
    /// The template type name.
    fn resource_type(self) -> &'static str {
        match self {
            Self::Bucket => "AWS::S3::Bucket",
            Self::Parameter => "AWS::SSM::Parameter",
        }
    }

    /// One revision's declaration of the resource under the physical name `name`, carrying
    /// `policy` as its `UpdateReplacePolicy` where the revision declares one.
    fn declaration(self, name: &str, policy: Option<&str>) -> Value {
        let mut declaration = match self {
            Self::Bucket => json!({
                "Type": self.resource_type(),
                "Properties": {"BucketName": name},
            }),
            Self::Parameter => json!({
                "Type": self.resource_type(),
                "Properties": {"Type": "String", "Name": name, "Value": PARAMETER_VALUE},
            }),
        };
        if let (Some(policy), Some(members)) = (policy, declaration.as_object_mut()) {
            members.insert(
                "UpdateReplacePolicy".to_string(),
                Value::String(policy.to_string()),
            );
        }
        declaration
    }

    /// One revision's whole template.
    fn template(self, name: &str, policy: Option<&str>) -> String {
        json!({"Resources": {LOGICAL_ID: self.declaration(name, policy)}}).to_string()
    }
}

/// Whether the service that owns the resource still holds it under `name`.
async fn still_held(router: &MultiServiceRouter, kind: Kind, name: &str) -> bool {
    match kind {
        Kind::Bucket => s3(router, "HEAD", &format!("/{name}"), b"").await.status == 200,
        Kind::Parameter => {
            let (code, _) = ssm(router, "GetParameter", &json!({"Name": name})).await;
            code == 200
        }
    }
}

/// Every DELETE-family status the stack recorded for `logical_id`, OLDEST FIRST — what says
/// what became of the physical resource the deployment stopped recording.
async fn delete_statuses(case: &str, router: &MultiServiceRouter, stack: &str) -> Vec<String> {
    let (code, body) = call(router, "DescribeStackEvents", &[member("StackName", stack)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: DescribeStackEvents must answer 200, got {code} {body}"
    );
    let mut statuses: Vec<String> = xml_blocks(&body, "member")
        .iter()
        .filter(|event| xml_text(event, "LogicalResourceId").as_deref() == Some(LOGICAL_ID))
        .filter_map(|event| xml_text(event, "ResourceStatus"))
        .filter(|reported| reported.starts_with("DELETE_"))
        .collect();
    // `DescribeStackEvents` answers "events ... with the most recently added events first".
    statuses.reverse();
    statuses
}

/// What a policy owes the event stream: one `DELETE_SKIPPED` where the resource is kept, and
/// the opened-then-concluded pair where it is deleted.
fn owed_statuses(retained: bool) -> Vec<&'static str> {
    if retained {
        vec![resource_status::DELETE_SKIPPED]
    } else {
        vec![
            resource_status::DELETE_IN_PROGRESS,
            resource_status::DELETE_COMPLETE,
        ]
    }
}

/// One row of the replacement table: where the `UpdateReplacePolicy` is declared, and what the
/// old physical resource is therefore owed.
struct Row {
    case: &'static str,
    stack: &'static str,
    kind: Kind,
    /// The policy the revision IN FORCE declares, `None` for one that declares none.
    in_force: Option<&'static str>,
    /// The policy the DEPLOYED revision declares — the one the rule reads.
    deployed: Option<&'static str>,
    first: &'static str,
    second: &'static str,
    /// Whether the replaced bucket holds an object of its own before the rename.
    holds_an_object: bool,
    /// Whether the old physical resource must survive the replacement.
    retains_the_old: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a bucket in use whose deployed revision adds UpdateReplacePolicy Retain",
            stack: "deployed-policy-bucket-added-retain",
            kind: Kind::Bucket,
            in_force: None,
            deployed: Some(deletion_policy::RETAIN),
            first: "deployed-policy-bucket-added-retain-one",
            second: "deployed-policy-bucket-added-retain-two",
            holds_an_object: true,
            retains_the_old: true,
        },
        Row {
            case: "an empty bucket whose deployed revision adds UpdateReplacePolicy Retain",
            stack: "deployed-policy-bucket-added-retain-empty",
            kind: Kind::Bucket,
            in_force: None,
            deployed: Some(deletion_policy::RETAIN),
            first: "deployed-policy-bucket-added-retain-empty-one",
            second: "deployed-policy-bucket-added-retain-empty-two",
            holds_an_object: false,
            retains_the_old: true,
        },
        Row {
            case: "a bucket whose deployed revision DROPS the UpdateReplacePolicy Retain it had",
            stack: "deployed-policy-bucket-dropped-retain",
            kind: Kind::Bucket,
            in_force: Some(deletion_policy::RETAIN),
            deployed: None,
            first: "deployed-policy-bucket-dropped-retain-one",
            second: "deployed-policy-bucket-dropped-retain-two",
            holds_an_object: false,
            retains_the_old: false,
        },
        Row {
            case: "a bucket whose deployed revision turns UpdateReplacePolicy Retain into Delete",
            stack: "deployed-policy-bucket-retain-to-delete",
            kind: Kind::Bucket,
            in_force: Some(deletion_policy::RETAIN),
            deployed: Some(deletion_policy::DELETE),
            first: "deployed-policy-bucket-retain-to-delete-one",
            second: "deployed-policy-bucket-retain-to-delete-two",
            holds_an_object: false,
            retains_the_old: false,
        },
        Row {
            case: "a bucket both revisions declare UpdateReplacePolicy Retain on",
            stack: "deployed-policy-bucket-retain-throughout",
            kind: Kind::Bucket,
            in_force: Some(deletion_policy::RETAIN),
            deployed: Some(deletion_policy::RETAIN),
            first: "deployed-policy-bucket-retain-throughout-one",
            second: "deployed-policy-bucket-retain-throughout-two",
            holds_an_object: false,
            retains_the_old: true,
        },
        Row {
            case: "a bucket neither revision declares a policy on",
            stack: "deployed-policy-bucket-no-policy",
            kind: Kind::Bucket,
            in_force: None,
            deployed: None,
            first: "deployed-policy-bucket-no-policy-one",
            second: "deployed-policy-bucket-no-policy-two",
            holds_an_object: false,
            retains_the_old: false,
        },
        Row {
            case: "a parameter whose deployed revision adds UpdateReplacePolicy Retain",
            stack: "deployed-policy-parameter-added-retain",
            kind: Kind::Parameter,
            in_force: None,
            deployed: Some(deletion_policy::RETAIN),
            first: "/deployed-policy/added-retain/first",
            second: "/deployed-policy/added-retain/second",
            holds_an_object: false,
            retains_the_old: true,
        },
        Row {
            case: "a parameter whose deployed revision drops the UpdateReplacePolicy it had",
            stack: "deployed-policy-parameter-dropped-retain",
            kind: Kind::Parameter,
            in_force: Some(deletion_policy::RETAIN),
            deployed: None,
            first: "/deployed-policy/dropped-retain/first",
            second: "/deployed-policy/dropped-retain/second",
            holds_an_object: false,
            retains_the_old: false,
        },
    ]
}

/// RULE: see the module header — the old physical resource of a replacement is governed by the
/// `UpdateReplacePolicy` of the declaration the update DEPLOYS.
#[tokio::test]
async fn a_replacement_reads_the_policy_of_the_template_it_deploys() {
    for row in rows() {
        let Row {
            case,
            stack,
            kind,
            in_force,
            deployed,
            first,
            second,
            holds_an_object,
            retains_the_old,
        } = row;
        let router = router();

        // The revision that CREATES the resource, under the first physical name and the policy
        // the row puts in force.
        let (code, body) =
            create_stack(&router, stack, &kind.template(first, in_force), &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the create must be accepted, got {code} {body}"
        );
        let created = settled_stack_status(case, &router, REGION, stack).await;
        assert_eq!(
            created,
            status::CREATE_COMPLETE,
            "case {case:?}: expected the create to complete, got {created:?}"
        );
        assert!(
            still_held(&router, kind, first).await,
            "case {case:?}: expected {} to hold {first:?} after the create",
            kind.resource_type()
        );

        if holds_an_object {
            let stored = s3(
                &router,
                "PUT",
                &format!("/{first}/{HELD_KEY}"),
                b"bytes the clients of the old resource are still reading",
            )
            .await;
            assert_eq!(
                stored.status, 200,
                "case {case:?}: the object must be stored first, got {} {}",
                stored.status, stored.body
            );
        }

        // ...and the revision that RENAMES it, carrying the policy the row deploys: the name is
        // create-only, so this declaration asks for a resource the one that exists cannot be.
        let (code, body) = call(
            &router,
            "UpdateStack",
            &[
                member("StackName", stack),
                member("TemplateBody", &kind.template(second, deployed)),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: the update must be accepted, got {code} {body}"
        );
        let updated = settled_stack_status(case, &router, REGION, stack).await;
        assert_eq!(
            updated,
            status::UPDATE_COMPLETE,
            "case {case:?}: expected the replacing update to complete, got {updated:?}"
        );

        // What the cleanup phase did with the OLD physical resource, as the event stream
        // reports it.
        let statuses = delete_statuses(case, &router, stack).await;
        let owed = owed_statuses(retains_the_old);
        assert_eq!(
            statuses, owed,
            "case {case:?}: with {in_force:?} in force and {deployed:?} deployed, expected the \
             cleanup of {first:?} to report {owed:?} and nothing else, got {statuses:?}"
        );

        // ...and as the service that OWNS the resource answers: the replacement is there, and
        // the resource it replaced survived exactly where the deployed policy keeps it.
        assert!(
            still_held(&router, kind, second).await,
            "case {case:?}: expected {} to hold the replacement {second:?}",
            kind.resource_type()
        );
        let old = still_held(&router, kind, first).await;
        assert_eq!(
            old, retains_the_old,
            "case {case:?}: with {deployed:?} deployed, expected {} to {} {first:?}, got held \
             {old}",
            kind.resource_type(),
            if retains_the_old {
                "still hold"
            } else {
                "no longer hold"
            }
        );
    }
}

/// The logical id of the resource the removal rows keep, so the deployed template still
/// declares a resource of its own.
const KEPT_LOGICAL_ID: &str = "Kept";

/// One row of the removal table: the `DeletionPolicy` the template IN FORCE declares on the
/// resource the deployed template no longer declares at all.
struct Removal {
    case: &'static str,
    stack: &'static str,
    /// The `DeletionPolicy` of the declaration in force, `None` for one that declares none.
    in_force: Option<&'static str>,
    dropped: &'static str,
    kept: &'static str,
    /// Whether the dropped resource must survive the removal.
    retained: bool,
}

fn removals() -> Vec<Removal> {
    vec![
        Removal {
            case: "a bucket dropped under the DeletionPolicy Retain in force",
            stack: "deployed-policy-removal-retain",
            in_force: Some(deletion_policy::RETAIN),
            dropped: "deployed-policy-removal-retain-dropped",
            kept: "deployed-policy-removal-retain-kept",
            retained: true,
        },
        Removal {
            case: "a bucket dropped under the DeletionPolicy Delete in force",
            stack: "deployed-policy-removal-delete",
            in_force: Some(deletion_policy::DELETE),
            dropped: "deployed-policy-removal-delete-dropped",
            kept: "deployed-policy-removal-delete-kept",
            retained: false,
        },
        Removal {
            case: "a bucket dropped with no DeletionPolicy declared",
            stack: "deployed-policy-removal-default",
            in_force: None,
            dropped: "deployed-policy-removal-default-dropped",
            kept: "deployed-policy-removal-default-kept",
            retained: false,
        },
    ]
}

/// RULE: see the module header — a resource the deployed template no longer declares carries no
/// declaration in it, so the `DeletionPolicy` of the last template that declared it governs.
#[tokio::test]
async fn a_removal_reads_the_deletion_policy_of_the_template_that_declared_it() {
    for removal in removals() {
        let Removal {
            case,
            stack,
            in_force,
            dropped,
            kept,
            retained,
        } = removal;
        let router = router();
        let mut declaration = json!({
            "Type": "AWS::S3::Bucket",
            "Properties": {"BucketName": dropped},
        });
        if let (Some(policy), Some(members)) = (in_force, declaration.as_object_mut()) {
            members.insert(
                "DeletionPolicy".to_string(),
                Value::String(policy.to_string()),
            );
        }
        let kept_declaration = json!({
            "Type": "AWS::S3::Bucket",
            "Properties": {"BucketName": kept},
        });
        let before = json!({"Resources": {
            LOGICAL_ID: declaration,
            KEPT_LOGICAL_ID: kept_declaration.clone(),
        }})
        .to_string();
        let after = json!({"Resources": {KEPT_LOGICAL_ID: kept_declaration}}).to_string();

        let (code, body) = create_stack(&router, stack, &before, &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: the create must be accepted, got {code} {body}"
        );
        let created = settled_stack_status(case, &router, REGION, stack).await;
        assert_eq!(
            created,
            status::CREATE_COMPLETE,
            "case {case:?}: expected the create to complete, got {created:?}"
        );

        let (code, body) = call(
            &router,
            "UpdateStack",
            &[
                member("StackName", stack),
                member("TemplateBody", &after),
            ],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: the update must be accepted, got {code} {body}"
        );
        let updated = settled_stack_status(case, &router, REGION, stack).await;
        assert_eq!(
            updated,
            status::UPDATE_COMPLETE,
            "case {case:?}: expected the update that drops the resource to complete, got \
             {updated:?}"
        );

        let statuses = delete_statuses(case, &router, stack).await;
        let owed = owed_statuses(retained);
        assert_eq!(
            statuses, owed,
            "case {case:?}: with {in_force:?} declared on the resource the deployed template \
             drops, expected its removal to report {owed:?}, got {statuses:?}"
        );
        let old = still_held(&router, Kind::Bucket, dropped).await;
        assert_eq!(
            old, retained,
            "case {case:?}: expected Amazon S3 to {} {dropped:?}, got held {old}",
            if retained {
                "still hold"
            } else {
                "no longer hold"
            }
        );
    }
}
