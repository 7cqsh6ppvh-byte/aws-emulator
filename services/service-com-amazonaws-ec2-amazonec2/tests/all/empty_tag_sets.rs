// SPDX-License-Identifier: CC0-1.0

//! Whether a reported EC2 shape carries a `tagSet` element when it holds NO tags, driven
//! over the wire the service speaks (`ec2Query`, through the shared [`super::ec2_query`]
//! harness).
//!
//! The rule under test: for the reported shapes the live wire answers with no `tagSet`
//! element at all when the resource holds no tags, this service writes no such element
//! either — however the resource came to hold none (nothing ever tagged it, or `DeleteTags`
//! removed its last tag, by key, by key and value, or by naming no tag at all) and whichever
//! operation reports it. A tag list that holds anything is written exactly as before, and a
//! reported shape whose recorded answer DOES carry the empty element keeps it: whether an
//! empty tag list is written is a fact of the shape, not of the protocol.
//!
//! The rows of each table are distinct inputs along what the rule generalises over: which
//! reported shape holds the tags, how the resource came to hold none, and how many tags it
//! holds when it holds some. No row is the specification.

use std::collections::BTreeMap;

use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{element, tag_specification, tagging};
use super::wire::{child, child_text, document, set_items};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// A `(key, value)` request parameter.
fn p(key: &str, value: &str) -> (String, String) {
    (key.to_string(), value.to_string())
}

/// One emulator with the EC2 service mounted on it.
fn emulator() -> MultiServiceRouter {
    super::ec2_query::emulator().0
}

/// One `action` call that has to succeed, and the body it answered.
async fn ok(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(String, String)],
) -> String {
    let (status, body) = super::ec2_query::call(router, REGION, action, params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {action} must answer HTTP 200, got {status} with body {body}"
    );
    body
}

/// One reported shape of the catalogue: the resource kind as a `TagSpecification` names it,
/// the operation that reports it, the parameter that narrows that report to one resource, and
/// the element the reported resource's own id is written under.
struct Kind {
    /// The `ResourceType` a create's `TagSpecification` carries for this kind.
    resource_type: &'static str,
    /// The operation that reports one resource of this kind.
    describe: &'static str,
    /// The parameter that narrows that report to the one resource.
    narrow: &'static str,
    /// The element the reported resource's own id sits in, which is what identifies the
    /// reported item inside the response's set.
    id_element: &'static str,
}

/// Every reported shape this suite drives — one per shape of the catalogue the rule names,
/// so no single shape is the specification.
const KINDS: [Kind; 5] = [
    Kind {
        resource_type: "elastic-ip",
        describe: "DescribeAddresses",
        narrow: "AllocationId.1",
        id_element: "allocationId",
    },
    Kind {
        resource_type: "vpc",
        describe: "DescribeVpcs",
        narrow: "VpcId.1",
        id_element: "vpcId",
    },
    Kind {
        resource_type: "subnet",
        describe: "DescribeSubnets",
        narrow: "SubnetId.1",
        id_element: "subnetId",
    },
    Kind {
        resource_type: "security-group",
        describe: "DescribeSecurityGroups",
        narrow: "GroupId.1",
        id_element: "groupId",
    },
    Kind {
        resource_type: "launch-template",
        describe: "DescribeLaunchTemplates",
        narrow: "LaunchTemplateId.1",
        id_element: "launchTemplateId",
    },
];

/// The block the fixture VPC of every row holds, and the `/24` a subnet row cuts out of it.
const VPC_BLOCK: &str = "10.42.0.0/16";
const SUBNET_BLOCK: &str = "10.42.1.0/24";

/// Create one resource of `kind`, tagged with `tags` at the create, and answer its id.
async fn create(
    router: &MultiServiceRouter,
    case: &str,
    kind: &Kind,
    tags: &[(&str, &str)],
) -> String {
    let tagging_params = tag_specification(kind.resource_type, tags);
    let (action, mut params) = match kind.resource_type {
        "elastic-ip" => ("AllocateAddress", vec![p("Domain", "vpc")]),
        "vpc" => ("CreateVpc", vec![p("CidrBlock", VPC_BLOCK)]),
        "subnet" => {
            let vpc_id = created_vpc(router, case).await;
            (
                "CreateSubnet",
                vec![p("VpcId", &vpc_id), p("CidrBlock", SUBNET_BLOCK)],
            )
        }
        "security-group" => {
            let vpc_id = created_vpc(router, case).await;
            (
                "CreateSecurityGroup",
                vec![
                    p("GroupName", "a-group-this-suite-tags"),
                    p("GroupDescription", "a group this suite tags"),
                    p("VpcId", &vpc_id),
                ],
            )
        }
        "launch-template" => (
            "CreateLaunchTemplate",
            vec![
                p("LaunchTemplateName", "a-template-this-suite-tags"),
                p("LaunchTemplateData.ImageId", "ami-00000000000000001"),
            ],
        ),
        other => panic!("case {case:?}: this suite knows no resource kind {other:?}"),
    };
    params.extend(tagging_params);
    let body = ok(router, case, action, &params).await;
    element(&body, kind.id_element).unwrap_or_else(|| {
        panic!("case {case:?}: {action} must report the <{}> it minted: {body}", kind.id_element)
    })
}

/// One VPC, as the owner of the kinds that need one.
async fn created_vpc(router: &MultiServiceRouter, case: &str) -> String {
    let body = ok(router, case, "CreateVpc", &[p("CidrBlock", VPC_BLOCK)]).await;
    element(&body, "vpcId")
        .unwrap_or_else(|| panic!("case {case:?}: CreateVpc must report its id: {body}"))
}

/// The report `kind`'s own describe answers for `resource_id`.
async fn described(
    router: &MultiServiceRouter,
    case: &str,
    kind: &Kind,
    resource_id: &str,
) -> String {
    ok(
        router,
        case,
        kind.describe,
        &[p(kind.narrow, resource_id)],
    )
    .await
}

/// Whether the reported resource of `body` — the element carrying `id_element` — has a
/// `tagSet` child element AT ALL.
///
/// The presence check reads the element rather than its text, because a present-but-empty
/// container (`<tagSet/>`) carries no text: only element absence shows that no tag set was
/// reported.
fn reports_a_tag_set(case: &str, body: &str, id_element: &str) -> bool {
    let parsed = document(case, body);
    let item = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, id_element).is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no reported <{id_element}> in {body}"));
    child(item, "tagSet").is_some()
}

/// The tags the reported resource of `body` carries, as key -> value.
fn reported_tags(case: &str, body: &str, id_element: &str) -> BTreeMap<String, String> {
    let parsed = document(case, body);
    let item = parsed
        .descendants()
        .find(|node| node.is_element() && child(*node, id_element).is_some())
        .unwrap_or_else(|| panic!("case {case:?}: no reported <{id_element}> in {body}"));
    set_items(item, "tagSet")
        .into_iter()
        .filter_map(|tag| {
            Some((
                child_text(tag, "key")?,
                child_text(tag, "value").unwrap_or_default(),
            ))
        })
        .collect()
}

/// One way a resource ends up holding no tags: the tags its create assigned, and the
/// `DeleteTags` selectors that remove them (none at all means the create assigned none).
struct Emptied {
    case: &'static str,
    created_with: &'static [(&'static str, &'static str)],
    /// The `Tag.N.*` selectors of the `DeleteTags` call, as `(key, value)` where a `None`
    /// value is the bare-key form; an empty slice with tags created means a `DeleteTags`
    /// naming no tag at all.
    removes: &'static [(&'static str, Option<&'static str>)],
    /// Whether a `DeleteTags` call is made at all.
    deletes: bool,
}

/// The ways a resource of any kind comes to hold no tags.
const EMPTIED: [Emptied; 5] = [
    Emptied {
        case: "nothing ever tagged it",
        created_with: &[],
        removes: &[],
        deletes: false,
    },
    Emptied {
        case: "its only tag removed by key",
        created_with: &[("Name", "only")],
        removes: &[("Name", None)],
        deletes: true,
    },
    Emptied {
        case: "its only tag removed by key and the value it holds",
        created_with: &[("Name", "only")],
        removes: &[("Name", Some("only"))],
        deletes: true,
    },
    Emptied {
        case: "its last tag removed, two tags named at once",
        created_with: &[("Name", "pair"), ("Tier", "web")],
        removes: &[("Name", None), ("Tier", Some("web"))],
        deletes: true,
    },
    Emptied {
        case: "every tag removed by a request naming no tag at all",
        created_with: &[("Name", "trio"), ("Tier", "db"), ("Blank", "")],
        removes: &[],
        deletes: true,
    },
];

/// The rule: a resource of a catalogued shape that holds no tags is reported with no
/// `tagSet` element, whichever shape it is and however it came to hold none.
#[tokio::test]
async fn a_resource_of_a_catalogued_shape_with_no_tags_reports_no_tag_set() {
    for kind in &KINDS {
        for row in &EMPTIED {
            let case = format!("{}: {}", kind.resource_type, row.case);
            let router = emulator();
            let resource_id = create(&router, &case, kind, row.created_with).await;

            if row.deletes {
                let mut params = vec![p("ResourceId.1", &resource_id)];
                for (position, (key, value)) in row.removes.iter().enumerate() {
                    params.push((format!("Tag.{}.Key", position + 1), (*key).to_string()));
                    if let Some(value) = value {
                        params.push((format!("Tag.{}.Value", position + 1), (*value).to_string()));
                    }
                }
                let _ = ok(&router, &case, "DeleteTags", &params).await;
            }

            let body = described(&router, &case, kind, &resource_id).await;
            let tags = reported_tags(&case, &body, kind.id_element);
            assert!(
                tags.is_empty(),
                "case {case:?}: expected the resource to hold no tags, got {tags:?} in {body}"
            );
            let reported = reports_a_tag_set(&case, &body, kind.id_element);
            assert!(
                !reported,
                "case {case:?}: expected no tagSet element at all, got one in {body}"
            );
        }
    }
}

/// The other side of the rule: a resource that DOES hold tags reports them, as the items of
/// a `tagSet` element that is written exactly as before.
///
/// The rows differ in how many tags the resource carries (one, two, three) and in the tags'
/// values (plain values and an empty one), because the omission is about an empty list and
/// nothing else.
#[tokio::test]
async fn a_resource_that_holds_tags_still_reports_them() {
    let rows: [(&str, &[(&str, &str)]); 3] = [
        ("one tag", &[("Name", "solo")]),
        ("two tags", &[("Name", "pair"), ("Tier", "web")]),
        (
            "three tags, one with an empty value",
            &[("Name", "trio"), ("Tier", "db"), ("Blank", "")],
        ),
    ];

    for kind in &KINDS {
        for (row, tags) in rows {
            let case = format!("{}: {row}", kind.resource_type);
            let router = emulator();
            let resource_id = create(&router, &case, kind, tags).await;

            let body = described(&router, &case, kind, &resource_id).await;
            let expected: BTreeMap<String, String> = tags
                .iter()
                .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                .collect();
            let reported = reported_tags(&case, &body, kind.id_element);
            assert_eq!(
                reported, expected,
                "case {case:?}: expected every tag as an item of the tagSet, got {body}"
            );
            assert!(
                reports_a_tag_set(&case, &body, kind.id_element),
                "case {case:?}: expected the tagSet element that carries them, got {body}"
            );
        }
    }
}

/// Tagging a resource AFTER its last tag was removed brings the element back: the omission
/// is a reading of what the resource holds now, not a one-way change to the record.
#[tokio::test]
async fn a_resource_tagged_again_reports_the_tag_set_again() {
    for kind in &KINDS {
        let case = format!("{}: tagged again after its last tag went", kind.resource_type);
        let router = emulator();
        let resource_id = create(&router, &case, kind, &[("Name", "first")]).await;

        let _ = ok(
            &router,
            &case,
            "DeleteTags",
            &[p("ResourceId.1", &resource_id), p("Tag.1.Key", "Name")],
        )
        .await;
        let emptied = described(&router, &case, kind, &resource_id).await;
        assert!(
            !reports_a_tag_set(&case, &emptied, kind.id_element),
            "case {case:?}: expected no tagSet once the last tag went, got {emptied}"
        );

        let _ = ok(
            &router,
            &case,
            "CreateTags",
            &tagging(&resource_id, &[("Name", "second")]),
        )
        .await;
        let retagged = described(&router, &case, kind, &resource_id).await;
        let reported = reported_tags(&case, &retagged, kind.id_element);
        assert_eq!(
            reported,
            BTreeMap::from([("Name".to_string(), "second".to_string())]),
            "case {case:?}: expected the tag written after the removal, got {retagged}"
        );
    }
}

/// The rule is keyed on the reported SHAPE: a shape whose recorded answer carries the
/// `tagSet` element present and empty keeps it.
///
/// Two rows, each a shape the catalogue does not name, reported by an operation of its own:
/// the security groups of a VPC (`SecurityGroupForVpc`, a different shape from the
/// `SecurityGroup` the catalogue names, reported for the default group no request tagged)
/// and a VPC's ClassicLink status (`VpcClassicLink`, a different shape from `Vpc`).
#[tokio::test]
async fn a_shape_outside_the_catalogue_keeps_its_empty_tag_set() {
    let case = "the default security group of a VPC, through GetSecurityGroupsForVpc";
    let router = emulator();
    let vpc_id = created_vpc(&router, case).await;

    let body = ok(
        &router,
        case,
        "GetSecurityGroupsForVpc",
        &[p("VpcId", &vpc_id)],
    )
    .await;
    assert!(
        reports_a_tag_set(case, &body, "primaryVpcId"),
        "case {case:?}: expected the empty tagSet this shape's recorded answer carries, got {body}"
    );

    let case = "a VPC's ClassicLink status, through DescribeVpcClassicLink";
    let body = ok(
        &router,
        case,
        "DescribeVpcClassicLink",
        &[p("VpcId.1", &vpc_id)],
    )
    .await;
    assert!(
        reports_a_tag_set(case, &body, "classicLinkEnabled"),
        "case {case:?}: expected the empty tagSet this shape's recorded answer carries, got {body}"
    );
}
