// SPDX-License-Identifier: CC0-1.0

//! What a launch-template write ANSWERS when one of its launch parameters resolves to nothing,
//! and what the steps AFTER it can still do.
//!
//! The rule under test: **a launch-template write whose launch parameters name an instance
//! type the published catalog does not hold is SERVED — the template is created complete, with
//! the identity, the principal, the operator, the tags and the version counters a created
//! template reports — and the unresolvable parameter is reported on the response's advisory
//! `warning.errorSet` instead of refusing the call.** "The error codes and error messages that
//! are returned for the parameters or parameter combinations that are not valid when a new
//! launch template or new version of a launch template is created" (`ValidationWarning`, the
//! shape the `Warning` member of both writes targets) is the channel such a parameter is
//! answered on, and neither write binds an error for it.
//!
//! The half this suite adds to the write's own suite
//! (`super::launch_template_unpublished_instance_type`, which pins the finding itself across
//! the forms a value can miss the catalog by) is that being SERVED is what the caller gets out
//! of it: a template that was created is a template the LATER steps of a workflow can resolve.
//! So every row reads the created template back by NAME and by ID through
//! `DescribeLaunchTemplates`, reads its one version through
//! `DescribeLaunchTemplateVersions` — the parameters are kept exactly as sent, a finding being
//! advisory — and finally deletes it by name, which is what a workflow's teardown does. A
//! refusal at the write would take every one of those steps down with it.
//!
//! The rows differ along what the rule generalises over: HOW the named type misses the catalog
//! (a family that does not exist, a size a published family does not offer, a family stated
//! with no size, a published type in another ASCII case), beside a published type as the
//! control row that earns no finding at all, and how many tags the create assigns (none, one,
//! several) — the tags being part of the template a served write has to report. Each row
//! first asks the service's OWN catalog whether the value is published, so the table is read
//! against that catalog rather than against a copy of it.

use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element, tag_specification, unescaped};
use super::wire::{child, child_text, document, is_long_id, reported_operator, set_items};

/// The Region every call of this suite is signed for. A launch template carries no Region
/// member, so the Region only selects the ec2Query envelope.
const REGION: &str = "us-west-2";

/// An AMI id of the right FORM for the launch parameters every row carries: a template stores
/// its parameters without resolving them, so which image it names is not the subject here.
const SOME_AMI: &str = "ami-0123456789abcdef0";

/// The resource type a launch template's tags are assigned under: "to tag the launch template,
/// the resource type must be launch-template" (`CreateLaunchTemplate$TagSpecifications`).
const LAUNCH_TEMPLATE_RESOURCE: &str = "launch-template";

/// One finding, as a row asserts it: the code and the message.
type Finding = (String, String);

/// One row: the case, the instance type the write names, whether the catalog publishes it, the
/// name the template is created under, and the tags the create assigns.
struct Row {
    case: &'static str,
    instance_type: &'static str,
    published: bool,
    name: &'static str,
    tags: &'static [(&'static str, &'static str)],
}

/// The rows the rule is asserted over.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a published type, the control row that earns no finding",
            instance_type: "t3.micro",
            published: true,
            name: "probe.published",
            tags: &[("workflow", "launch-template")],
        },
        Row {
            case: "a family the catalog does not have at all",
            instance_type: "sim2real.invalid-type",
            published: false,
            name: "probe.unknown-family",
            tags: &[("workflow", "launch-template")],
        },
        Row {
            case: "a size a published family does not offer",
            instance_type: "t3.enormous",
            published: false,
            name: "probe/unknown-size",
            tags: &[],
        },
        Row {
            case: "a family stated with no size",
            instance_type: "m5",
            published: false,
            name: "probe-no-size",
            tags: &[("one", "1"), ("two", "2"), ("three", "3")],
        },
        Row {
            case: "a published type in another ASCII case",
            instance_type: "T3.MICRO",
            published: false,
            name: "probe_other_case",
            tags: &[("workflow", "launch-template"), ("stage", "create")],
        },
    ]
}

/// A `(key, value)` request parameter.
fn p(key: &str, value: &str) -> (String, String) {
    (key.to_string(), value.to_string())
}

/// One `LaunchTemplateData.<member>` parameter.
fn data(member: &str, value: &str) -> (String, String) {
    p(&format!("LaunchTemplateData.{member}"), value)
}

/// One call that has to be SERVED, as the body it answered.
async fn served(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(String, String)],
) -> String {
    let (status, body) = call(router, REGION, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: an unresolvable launch parameter is advisory, so {action} answers 200, \
         got {status} with body {body}"
    );
    body
}

/// The findings a body reports, in the order it reported them — empty for a body carrying no
/// `warning` element at all.
fn findings(case: &str, body: &str) -> Vec<Finding> {
    let parsed = document(case, body);
    let Some(warning) = parsed
        .root_element()
        .children()
        .find(|node| node.is_element() && node.tag_name().name() == "warning")
    else {
        return Vec::new();
    };
    set_items(warning, "errorSet")
        .into_iter()
        .map(|item| {
            (
                child_text(item, "code").unwrap_or_default(),
                unescaped(&child_text(item, "message").unwrap_or_default()),
            )
        })
        .collect()
}

/// The finding an instance type the catalog does not hold earns, worded by the service's own
/// code and sentence for such a type rather than by a copy of either.
fn nonexistent(instance_type: &str) -> Finding {
    (
        ec2::state::INVALID_INSTANCE_TYPE.to_string(),
        ec2::state::nonexistent_instance_types_message(&[instance_type.to_string()]),
    )
}

/// The tags the one launch template a body carries reports, as a sorted list so nothing
/// asserted here depends on the order the set is written in.
fn reported_tags(case: &str, body: &str) -> Vec<(String, String)> {
    let parsed = document(case, body);
    let template = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, "launchTemplateId").is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no launch template in {body}"));
    let mut tags: Vec<(String, String)> = set_items(template, "tagSet")
        .into_iter()
        .map(|item| {
            (
                child_text(item, "key").unwrap_or_default(),
                child_text(item, "value").unwrap_or_default(),
            )
        })
        .collect();
    tags.sort();
    tags
}

/// The tags a row asked for, in the same sorted shape.
fn requested_tags(row: &Row) -> Vec<(String, String)> {
    let mut tags: Vec<(String, String)> = row
        .tags
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect();
    tags.sort();
    tags
}

/// The template a reader reports, as the members a workflow's later step resolves it by:
/// `(launchTemplateId, launchTemplateName, defaultVersionNumber, latestVersionNumber)`.
fn identity(case: &str, body: &str) -> (String, String, String, String) {
    let text = |name: &str| {
        element(body, name)
            .unwrap_or_else(|| panic!("case {case:?}: no <{name}> reported in {body}"))
    };
    (
        text("launchTemplateId"),
        text("launchTemplateName"),
        text("defaultVersionNumber"),
        text("latestVersionNumber"),
    )
}

/// RULE: the write is served, the template it created is complete, and every later step that
/// resolves that template — by name, by id, its versions, and the delete a teardown makes —
/// is served too, while the unresolvable parameter is reported advisorily.
#[tokio::test]
async fn a_write_whose_instance_type_resolves_to_nothing_still_creates_a_usable_template() {
    for row in rows() {
        let case = row.case;
        // The row is read against the service's own catalog first, so a table that drifted
        // from the model fails here rather than asserting the wrong half of the rule.
        let modelled = ec2::state::instance_type_is_modelled(row.instance_type);
        assert_eq!(
            modelled, row.published,
            "case {case:?}: expected the catalog to publish {:?} = {}, got {modelled}",
            row.instance_type, row.published
        );
        let expected_findings: Vec<Finding> = if row.published {
            Vec::new()
        } else {
            vec![nonexistent(row.instance_type)]
        };

        // A fresh emulator per row, so the ids and the one template each row reads back are
        // the ones its own create made.
        let (router, _engine) = super::ec2_query::emulator();

        let mut create = vec![
            p("LaunchTemplateName", row.name),
            data("ImageId", SOME_AMI),
            data("InstanceType", row.instance_type),
        ];
        create.extend(tag_specification(LAUNCH_TEMPLATE_RESOURCE, row.tags));
        let created = served(&router, case, "CreateLaunchTemplate", &create).await;

        let reported = findings(case, &created);
        assert_eq!(
            reported, expected_findings,
            "case {case:?}: expected the findings {expected_findings:?}, got {reported:?} in \
             {created}"
        );

        // The template the write created, as it reports it: the identity the later steps
        // resolve it by, and the counters its one version gave it.
        let created_identity = identity(case, &created);
        assert!(
            is_long_id("lt", &created_identity.0),
            "case {case:?}: expected an EC2 launch-template id, got {:?} in {created}",
            created_identity.0
        );
        assert_eq!(
            (
                created_identity.1.as_str(),
                created_identity.2.as_str(),
                created_identity.3.as_str()
            ),
            (row.name, "1", "1"),
            "case {case:?}: expected the name the request sent and the one version the create \
             minted, got {created_identity:?} in {created}"
        );
        // "The principal that created the launch template" (`LaunchTemplate$CreatedBy`) is the
        // IAM principal this call speaks for, the identity the emulator's own credential
        // belongs to, read from the one place that answers it rather than spelled out here.
        let created_by = element(&created, "createdBy");
        assert_eq!(
            created_by.as_deref(),
            Some(::service_common::caller_principal::ambient_user_arn().as_str()),
            "case {case:?}: expected the calling principal in createdBy, got {created_by:?} in \
             {created}"
        );
        // Nothing asked for a managing service provider, so the operator answers that no
        // provider manages this template rather than saying nothing about it.
        let operator = reported_operator(case, &created);
        assert_eq!(
            operator,
            (Some("false".to_string()), None),
            "case {case:?}: expected the operator of an unmanaged template to answer \
             (managed, principal) (Some(\"false\"), None), got {operator:?} in {created}"
        );
        let tags = reported_tags(case, &created);
        assert_eq!(
            tags,
            requested_tags(&row),
            "case {case:?}: expected the create to report the tags it was given, got {tags:?} \
             in {created}"
        );

        // THE LATER STEPS. By name first, which is the key a workflow that only knows the
        // name it asked for resolves the template by.
        let by_name = served(
            &router,
            case,
            "DescribeLaunchTemplates",
            &[p("LaunchTemplateName.1", row.name)],
        )
        .await;
        assert_eq!(
            identity(case, &by_name),
            created_identity,
            "case {case:?}: expected the reader to report the template the create made, got \
             {by_name}"
        );
        assert_eq!(
            reported_tags(case, &by_name),
            requested_tags(&row),
            "case {case:?}: expected the reader to report the same tags, got {by_name}"
        );
        // And by the id the create minted.
        let by_id = served(
            &router,
            case,
            "DescribeLaunchTemplates",
            &[p("LaunchTemplateId.1", &created_identity.0)],
        )
        .await;
        assert_eq!(
            identity(case, &by_id),
            created_identity,
            "case {case:?}: expected the same template by id, got {by_id}"
        );

        // Its one version, whose launch parameters are the ones the request carried: a
        // finding is advisory, so the type the caller sent is the type the version keeps.
        let versions = served(
            &router,
            case,
            "DescribeLaunchTemplateVersions",
            &[p("LaunchTemplateId", &created_identity.0)],
        )
        .await;
        let parsed = document(case, &versions);
        let stored: Vec<(String, Option<String>)> = parsed
            .descendants()
            .filter(|node| node.is_element() && child(*node, "versionNumber").is_some())
            .map(|node| {
                (
                    child_text(node, "versionNumber").unwrap_or_default(),
                    child(node, "launchTemplateData")
                        .and_then(|held| child_text(held, "instanceType")),
                )
            })
            .collect();
        assert_eq!(
            stored,
            vec![(
                "1".to_string(),
                Some(row.instance_type.to_string())
            )],
            "case {case:?}: expected the one version to keep {:?}, got {stored:?} in {versions}",
            row.instance_type
        );

        // The teardown: the delete resolves the template by the name the create was given and
        // answers with the template it removed.
        let deleted = served(
            &router,
            case,
            "DeleteLaunchTemplate",
            &[p("LaunchTemplateName", row.name)],
        )
        .await;
        assert_eq!(
            identity(case, &deleted),
            created_identity,
            "case {case:?}: expected the delete to report the template it removed, got {deleted}"
        );
    }
}
