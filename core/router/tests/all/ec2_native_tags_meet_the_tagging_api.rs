// SPDX-License-Identifier: CC0-1.0

//! A tag the Resource Groups Tagging API writes onto an Amazon EC2 ARN is that resource's
//! OWN EC2 tag.
//!
//! The rule under test: **a resource has ONE tag set, held by the service that OWNS it, so
//! the set this API reads and writes IS that service's own set** — `TagResources` "appl[ies]
//! one or more tags to the specified resources", and the resources are not this service's:
//! each belongs to the service whose namespace its ARN names. So for an EC2 ARN that names a
//! resource EC2 holds, the upserted pairs land on EC2's own tag set, EC2's own `DescribeTags`
//! reports them beside the pairs its `CreateTags` already wrote, `UntagResources` removes
//! exactly the keys it names from that same set — and because the set has no second copy
//! here, a resource deleted through EC2 leaves this API's answers with no untag anywhere.
//!
//! `core/router/tests/all/ec2_create_tags_reach_the_tagging_index.rs` pins the other
//! direction of that one tag set: a tag EC2 wrote is discoverable here. Two crates have to
//! agree for either direction to hold, so the suite lives here, on the router with both
//! services mounted on ONE engine (`super::ec2_tagging_wire`), which is how the emulator
//! runs.
//!
//! The rows span the resource kinds EC2 holds a tag set for and the shapes of a write: a key
//! the resource does not carry, a key it already carries (which is overwritten), an empty
//! value, several keys at once, and a resource EC2 had tagged nothing on.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_tagging_wire::{
    arn, create_tags, described_tags, ec2_ok, emulator, expected, p, poll_until, reported,
    selected, tag_map, tagging_ok, REGION,
};
use super::query_wire::element;

/// One resource kind, and the write this API performs on it.
struct Row {
    case: &'static str,
    /// The `ResourceType` the ARN of this kind carries, as EC2's own tag report spells it.
    kind: &'static str,
    /// What EC2's own `CreateTags` wrote on the resource first.
    seeded: &'static [(&'static str, &'static str)],
    /// What this API's `TagResources` then upserts.
    upserted: &'static [(&'static str, &'static str)],
    /// The set the resource carries once both writes have landed.
    settled: &'static [(&'static str, &'static str)],
    /// The keys this API's `UntagResources` then removes.
    withdrawn: &'static [&'static str],
    /// The set the resource carries after that removal.
    left: &'static [(&'static str, &'static str)],
}

/// The rows: five kinds EC2 holds a tag set for, spanning the shapes of a write — a key the
/// resource does not carry, a key it already carries (overwritten), an empty value
/// (`TagValueString` admits one, so it is a value and not an absence), several keys at once,
/// and a write onto a resource EC2 had tagged nothing on.
const ROWS: &[Row] = &[
    Row {
        case: "an internet gateway tagged beside EC2's own key",
        kind: "internet-gateway",
        seeded: &[("GatewayName", "edge")],
        upserted: &[("CostCentre", "cc-42")],
        settled: &[("CostCentre", "cc-42"), ("GatewayName", "edge")],
        withdrawn: &["CostCentre"],
        left: &[("GatewayName", "edge")],
    },
    Row {
        case: "a VPC whose EC2-written key this API overwrites",
        kind: "vpc",
        seeded: &[("VpcStage", "staging"), ("VpcTeam", "core")],
        upserted: &[("VpcStage", "released")],
        settled: &[("VpcStage", "released"), ("VpcTeam", "core")],
        withdrawn: &["VpcStage"],
        left: &[("VpcTeam", "core")],
    },
    Row {
        case: "a subnet tagged with an empty value",
        kind: "subnet",
        seeded: &[("SubnetName", "private")],
        upserted: &[("SubnetOwner", "")],
        settled: &[("SubnetName", "private"), ("SubnetOwner", "")],
        withdrawn: &["SubnetOwner"],
        left: &[("SubnetName", "private")],
    },
    Row {
        case: "a security group tagged with three keys at once",
        kind: "security-group",
        seeded: &[("GroupName", "ingress")],
        upserted: &[
            ("GroupEnvironment", "prod"),
            ("GroupProject", "orders"),
            ("GroupOwner", "billing"),
        ],
        settled: &[
            ("GroupEnvironment", "prod"),
            ("GroupName", "ingress"),
            ("GroupOwner", "billing"),
            ("GroupProject", "orders"),
        ],
        withdrawn: &["GroupProject", "GroupOwner"],
        left: &[("GroupEnvironment", "prod"), ("GroupName", "ingress")],
    },
    Row {
        case: "a route table EC2 had tagged nothing on",
        kind: "route-table",
        seeded: &[],
        upserted: &[("TablePath", "orders/dev us-east-1")],
        settled: &[("TablePath", "orders/dev us-east-1")],
        withdrawn: &["TablePath"],
        left: &[],
    },
];

/// The order the estate is torn down in: a VPC takes no delete while a resource of it
/// remains, so every other kind goes before the VPC that holds it. Columns: the kind, the
/// operation EC2 deletes it with, and the member that operation names it by.
const TEARDOWN: &[(&str, &str, &str)] = &[
    ("route-table", "DeleteRouteTable", "RouteTableId"),
    ("security-group", "DeleteSecurityGroup", "GroupId"),
    ("subnet", "DeleteSubnet", "SubnetId"),
    (
        "internet-gateway",
        "DeleteInternetGateway",
        "InternetGatewayId",
    ),
    ("vpc", "DeleteVpc", "VpcId"),
];

/// The estate: one resource of each [`ROWS`] kind, with the row's seeded tags written
/// through EC2's own `CreateTags`.
struct Estate {
    router: MultiServiceRouter,
    /// The `(resource id, ARN)` of each row's resource, in [`ROWS`] order.
    resources: Vec<(String, String)>,
}

impl Estate {
    /// Create the estate and seed each row's EC2-written tags.
    async fn create(case: &str) -> Self {
        let router = emulator();
        let vpc = element(
            &ec2_ok(
                &router,
                case,
                "CreateVpc",
                &[p("CidrBlock", "10.80.0.0/16")],
            )
            .await,
            "vpcId",
        );

        let mut resources: Vec<(String, String)> = Vec::with_capacity(ROWS.len());
        for row in ROWS {
            // Each kind is created through its OWN operation, and its id read back out of
            // that operation's answer rather than guessed. The VPC the other kinds are
            // created in IS the VPC row: one resource, one tag set.
            let resource_id = match row.kind {
                "vpc" => vpc.clone(),
                "internet-gateway" => element(
                    &ec2_ok(&router, case, "CreateInternetGateway", &[]).await,
                    "internetGatewayId",
                ),
                "subnet" => element(
                    &ec2_ok(
                        &router,
                        case,
                        "CreateSubnet",
                        &[
                            p("VpcId", &vpc),
                            p("CidrBlock", "10.80.1.0/24"),
                            p("AvailabilityZone", &format!("{REGION}a")),
                        ],
                    )
                    .await,
                    "subnetId",
                ),
                "security-group" => element(
                    &ec2_ok(
                        &router,
                        case,
                        "CreateSecurityGroup",
                        &[
                            p("VpcId", &vpc),
                            p("GroupName", "written-group"),
                            p("GroupDescription", "a group this API writes a tag onto"),
                        ],
                    )
                    .await,
                    "groupId",
                ),
                "route-table" => element(
                    &ec2_ok(&router, case, "CreateRouteTable", &[p("VpcId", &vpc)]).await,
                    "routeTableId",
                ),
                other => panic!("case {case:?}: the suite creates no {other}"),
            };
            if !row.seeded.is_empty() {
                create_tags(&router, row.case, &resource_id, row.seeded).await;
            }
            let minted = arn(row.kind, &resource_id);
            resources.push((resource_id, minted));
        }

        Self { router, resources }
    }

    /// The `(resource id, ARN)` of the resource of `kind`.
    fn of_kind(&self, kind: &str) -> (String, String) {
        ROWS.iter()
            .zip(&self.resources)
            .find(|(row, _)| row.kind == kind)
            .map(|(_, resource)| resource.clone())
            .unwrap_or_else(|| panic!("the estate holds no {kind}"))
    }

    /// This API's `TagResources` with `row`'s upserted pairs, which must fail no ARN.
    async fn tag(&self, row: &Row, arn: &str) {
        let answered = tagging_ok(
            &self.router,
            row.case,
            "TagResources",
            json!({ "ResourceARNList": [arn], "Tags": tag_map(row.upserted) }),
        )
        .await;
        assert_eq!(
            answered["FailedResourcesMap"],
            json!({}),
            "case {:?}: TagResources on {arn} must fail no resource, got {answered}",
            row.case
        );
    }
}

/// THE RULE: a `TagResources` write onto an EC2 ARN is the resource's own EC2 tag — EC2's
/// `DescribeTags` reports it merged with the pairs EC2 itself wrote, `GetResources` reports
/// the same one set, and `UntagResources` removes exactly the keys it names from it.
#[tokio::test]
async fn a_tag_written_through_this_api_is_the_resources_own_ec2_tag() {
    let estate = Estate::create("the EC2 estate this API writes onto").await;

    for (row, (resource_id, arn)) in ROWS.iter().zip(&estate.resources) {
        estate.tag(row, arn).await;

        let want = expected(row.settled);
        poll_until(row.case, "the resource's own EC2 tag set", || async {
            let got = described_tags(&estate.router, row.case, resource_id).await;
            if got == want {
                Ok(())
            } else {
                Err(format!("{got:?}"))
            }
        })
        .await;

        // One set, so this API's own read reports exactly what EC2's does.
        let page = tagging_ok(
            &estate.router,
            row.case,
            "GetResources",
            json!({ "ResourceARNList": [arn] }),
        )
        .await;
        let index = reported(row.case, &page);
        let got = index.get(arn).unwrap_or_else(|| {
            panic!(
                "case {:?}: GetResources must report {arn}, got {index:?}",
                row.case
            )
        });
        assert_eq!(
            got, &want,
            "case {:?}: expected GetResources to report {want:?} for {arn}, got {got:?}",
            row.case
        );

        let answered = tagging_ok(
            &estate.router,
            row.case,
            "UntagResources",
            json!({ "ResourceARNList": [arn], "TagKeys": row.withdrawn }),
        )
        .await;
        assert_eq!(
            answered["FailedResourcesMap"],
            json!({}),
            "case {:?}: UntagResources on {arn} must fail no resource, got {answered}",
            row.case
        );

        let left = expected(row.left);
        poll_until(row.case, "the removal from that same set", || async {
            let got = described_tags(&estate.router, row.case, resource_id).await;
            if got == left {
                Ok(())
            } else {
                Err(format!("{got:?}"))
            }
        })
        .await;
    }
}

/// THE RULE has one consequence nothing else pins: because the set this API wrote is the
/// RESOURCE'S, and not a second copy kept here, a resource deleted through EC2 is gone from
/// this API's answers with no untag anywhere — while every resource still standing keeps its
/// row.
#[tokio::test]
async fn a_tag_written_through_this_api_does_not_outlive_its_resource() {
    let case = "the estate this API tagged and EC2 then deleted";
    let estate = Estate::create(case).await;

    // One write through this API per resource, so every row of the index below is a tag this
    // API placed on the owning service's own tag set.
    for (row, (_, arn)) in ROWS.iter().zip(&estate.resources) {
        estate.tag(row, arn).await;
    }

    let mut standing: Vec<String> = estate
        .resources
        .iter()
        .map(|(_, arn)| arn.clone())
        .collect();
    standing.sort();
    poll_until(case, "a row per tagged resource", || async {
        let page = tagging_ok(&estate.router, case, "GetResources", json!({})).await;
        let found = selected(case, &page);
        if found == standing {
            Ok(())
        } else {
            Err(format!("{found:?}"))
        }
    })
    .await;

    for (kind, action, member) in TEARDOWN {
        let (resource_id, arn) = estate.of_kind(kind);
        ec2_ok(&estate.router, kind, action, &[p(member, &resource_id)]).await;
        standing.retain(|held| held != &arn);

        let still = standing.clone();
        poll_until(kind, "the withdrawal of the deleted resource's row", || async {
            let page = tagging_ok(&estate.router, kind, "GetResources", json!({})).await;
            let found = selected(kind, &page);
            if found == still {
                Ok(())
            } else {
                Err(format!("{found:?}"))
            }
        })
        .await;

        let page = tagging_ok(
            &estate.router,
            kind,
            "GetResources",
            json!({ "ResourceARNList": [&arn] }),
        )
        .await;
        let found = selected(kind, &page);
        assert!(
            found.is_empty(),
            "case {kind:?}: GetResources must report nothing for the deleted {arn}, got \
             {found:?}"
        );
    }
}
