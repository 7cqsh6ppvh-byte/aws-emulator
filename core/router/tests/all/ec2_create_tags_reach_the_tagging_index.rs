// SPDX-License-Identifier: CC0-1.0

//! A tag Amazon EC2's own `CreateTags` wrote is a row of the Resource Groups Tagging
//! index.
//!
//! The rule under test: **a resource has ONE tag set, held by the service that OWNS it, and
//! that set is what the tagging index reports for it under the ARN its owner mints** — so
//! `GetResources` answers one `ResourceTagMapping` per tagged resource of the Region,
//! selected by `TagFilters` (AND-ed across filters, each filter's `Values` OR-ed) and
//! narrowed by `ResourceTypeFilters` in the `service[:resourceType]` spelling the ARN
//! carries. A resource carrying no tag is in no answer: "GetResources does not return
//! untagged resources" (that operation's documentation).
//!
//! `core/router/tests/all/ec2_launch_tags_reach_the_tagging_index.rs` pins the same rule
//! for the tags a CREATE and a LAUNCH write through `TagSpecifications`. This suite pins it
//! for the tags EC2's own `CreateTags` writes afterwards, which is the other way a tag
//! reaches an EC2 resource, and spans the resource kinds and the tag-set shapes rather than
//! one of each: one key, several keys, an empty value, a value a second write overwrites,
//! and a value carrying punctuation.
//!
//! Two crates have to agree for the rule to hold — Amazon EC2 owns and stores the tags, the
//! tagging API projects them — so the suite lives here, on the router with both services
//! mounted on ONE engine (`super::ec2_tagging_wire`), which is how the emulator runs.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_tagging_wire::{
    arn, create_tags, ec2_ok, emulator, expected, p, poll_until, reported, selected, tagging_ok,
    REGION,
};
use super::query_wire::element;

/// One resource kind of the estate, and the tag set EC2's own `CreateTags` leaves on it.
///
/// `written` is applied first and `rewritten` after it, so a row whose second write names a
/// key the first one wrote pins the overwrite rule ("When you specify an existing tag key,
/// the value is overwritten with the new value", `CreateTags`); `settled` is what the
/// resource ends up carrying, and `filter` the one pair a client discovers it by.
struct Row {
    case: &'static str,
    /// The `ResourceType` the ARN of this kind carries, as EC2's own tag report spells it.
    kind: &'static str,
    written: &'static [(&'static str, &'static str)],
    rewritten: &'static [(&'static str, &'static str)],
    settled: &'static [(&'static str, &'static str)],
    filter: (&'static str, &'static str),
}

/// The rows: five kinds EC2 holds a tag set for, spanning the tag-set shapes — one key (the
/// internet gateway and the VPC the issue cites), three keys, an empty value
/// (`TagValueString` admits one, so it is a value and not an absence), a value a second
/// write overwrites, and a value carrying punctuation.
const ROWS: &[Row] = &[
    Row {
        case: "an internet gateway with one key",
        kind: "internet-gateway",
        written: &[("GatewayName", "edge")],
        rewritten: &[],
        settled: &[("GatewayName", "edge")],
        filter: ("GatewayName", "edge"),
    },
    Row {
        case: "a VPC with three keys",
        kind: "vpc",
        written: &[
            ("VpcName", "core"),
            ("VpcEnvironment", "prod"),
            ("VpcOwner", "billing"),
        ],
        rewritten: &[],
        settled: &[
            ("VpcEnvironment", "prod"),
            ("VpcName", "core"),
            ("VpcOwner", "billing"),
        ],
        filter: ("VpcEnvironment", "prod"),
    },
    Row {
        case: "a subnet with an empty tag value",
        kind: "subnet",
        written: &[("SubnetOwner", "")],
        rewritten: &[],
        settled: &[("SubnetOwner", "")],
        filter: ("SubnetOwner", ""),
    },
    Row {
        case: "a security group whose value a second write overwrites",
        kind: "security-group",
        written: &[("GroupStage", "staging"), ("GroupTeam", "core")],
        rewritten: &[("GroupStage", "released")],
        settled: &[("GroupStage", "released"), ("GroupTeam", "core")],
        filter: ("GroupStage", "released"),
    },
    Row {
        case: "a route table whose value carries punctuation",
        kind: "route-table",
        written: &[("TablePath", "orders/dev us-east-1")],
        rewritten: &[],
        settled: &[("TablePath", "orders/dev us-east-1")],
        filter: ("TablePath", "orders/dev us-east-1"),
    },
];

/// The estate: one resource of each [`ROWS`] kind, tagged through EC2's own `CreateTags`,
/// plus one subnet nothing ever tagged.
struct Estate {
    router: MultiServiceRouter,
    /// The ARN of each row's resource, in [`ROWS`] order.
    arns: Vec<String>,
    /// A subnet of the same VPC that NOTHING tagged.
    untagged: String,
}

impl Estate {
    /// Create the estate and write each row's tags.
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

        let mut arns: Vec<String> = Vec::with_capacity(ROWS.len());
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
                            p("GroupName", "indexed-group"),
                            p("GroupDescription", "a group the tagging index must report"),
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
            create_tags(&router, row.case, &resource_id, row.written).await;
            if !row.rewritten.is_empty() {
                create_tags(&router, row.case, &resource_id, row.rewritten).await;
            }
            arns.push(arn(row.kind, &resource_id));
        }

        let untagged = element(
            &ec2_ok(
                &router,
                case,
                "CreateSubnet",
                &[
                    p("VpcId", &vpc),
                    p("CidrBlock", "10.80.2.0/24"),
                    p("AvailabilityZone", &format!("{REGION}a")),
                ],
            )
            .await,
            "subnetId",
        );

        Self {
            router,
            arns,
            untagged: arn("subnet", &untagged),
        }
    }

    /// Every tagged ARN of the estate, in ARN order.
    fn every_arn(&self) -> Vec<String> {
        let mut arns = self.arns.clone();
        arns.sort();
        arns
    }

    /// The ARN of the resource of `kind`.
    fn arn_of(&self, kind: &str) -> String {
        ROWS.iter()
            .zip(&self.arns)
            .find(|(row, _)| row.kind == kind)
            .map(|(_, arn)| arn.clone())
            .unwrap_or_else(|| panic!("the estate holds no {kind}"))
    }
}

/// THE RULE: a tag EC2's own `CreateTags` wrote makes its resource discoverable by that
/// tag, under the ARN EC2 mints for it, carrying every pair EC2 holds for it.
#[tokio::test]
async fn a_tag_ec2_wrote_makes_its_resource_discoverable() {
    let estate = Estate::create("the natively tagged EC2 estate").await;

    for (row, arn) in ROWS.iter().zip(&estate.arns) {
        let (key, value) = row.filter;
        let want = expected(row.settled);
        let page = poll_until(row.case, "the index entry for the native tag", || async {
            let page = tagging_ok(
                &estate.router,
                row.case,
                "GetResources",
                json!({ "TagFilters": [{ "Key": key, "Values": [value] }] }),
            )
            .await;
            let index = reported(row.case, &page);
            let found: Vec<String> = index.keys().cloned().collect();
            if found == vec![arn.clone()] {
                Ok(index)
            } else {
                Err(format!("{found:?}"))
            }
        })
        .await;
        let got = page.get(arn).expect("the polled entry");
        assert_eq!(
            got, &want,
            "case {:?}: expected GetResources to report {want:?} for {arn}, got {got:?}",
            row.case
        );

        // The value a later write replaced selects nothing: there is one tag set, and the
        // overwrite left one value on the key.
        for (stale_key, stale_value) in row.written {
            if row
                .settled
                .iter()
                .any(|(key, value)| key == stale_key && value == stale_value)
            {
                continue;
            }
            let page = tagging_ok(
                &estate.router,
                row.case,
                "GetResources",
                json!({ "TagFilters": [{ "Key": stale_key, "Values": [stale_value] }] }),
            )
            .await;
            let found = selected(row.case, &page);
            assert!(
                found.is_empty(),
                "case {:?}: the overwritten {stale_key}={stale_value:?} must select nothing, \
                 got {found:?}",
                row.case
            );
        }
    }
}

/// THE RULE's selection: each filter form selects exactly the resources it names over the
/// one estate, and the resource nothing tagged is in no answer.
#[tokio::test]
async fn the_filters_select_the_natively_tagged_resources_they_name() {
    let case = "the natively tagged EC2 estate";
    let estate = Estate::create(case).await;

    // The whole estate has to be indexed before a narrowing filter means anything.
    poll_until(case, "every index entry", || async {
        let page = tagging_ok(&estate.router, case, "GetResources", json!({})).await;
        let found = selected(case, &page);
        if found == estate.every_arn() {
            Ok(())
        } else {
            Err(format!("{found:?}"))
        }
    })
    .await;

    let mut rows: Vec<(String, Value, Vec<String>)> = vec![
        (
            "the bare service token".to_string(),
            json!({ "ResourceTypeFilters": ["ec2"] }),
            estate.every_arn(),
        ),
        (
            "two qualified resource types".to_string(),
            json!({ "ResourceTypeFilters": ["ec2:vpc", "ec2:internet-gateway"] }),
            {
                let mut want = vec![estate.arn_of("vpc"), estate.arn_of("internet-gateway")];
                want.sort();
                want
            },
        ),
        (
            "a resource type nothing of the estate answers to".to_string(),
            json!({ "ResourceTypeFilters": ["ec2:snapshot"] }),
            Vec::new(),
        ),
        (
            "a tag key nothing carries".to_string(),
            json!({ "TagFilters": [{ "Key": "no-such-key" }] }),
            Vec::new(),
        ),
        (
            "two filters, one of which nothing carries".to_string(),
            json!({ "TagFilters": [
                { "Key": "GatewayName" },
                { "Key": "no-such-key" },
            ] }),
            Vec::new(),
        ),
        (
            "the ARN list naming the resource nothing tagged".to_string(),
            json!({ "ResourceARNList": [estate.untagged.clone()] }),
            Vec::new(),
        ),
    ];
    // One qualified type per kind: it selects that kind's resource and nothing else.
    for row in ROWS {
        rows.push((
            format!("the qualified type of {}", row.kind),
            json!({ "ResourceTypeFilters": [format!("ec2:{}", row.kind)] }),
            vec![estate.arn_of(row.kind)],
        ));
    }

    for (case, request, want) in rows {
        let page = tagging_ok(&estate.router, &case, "GetResources", request.clone()).await;
        let got = selected(&case, &page);
        assert_eq!(
            got, want,
            "case {case:?}: expected GetResources {request} to select {want:?}, got {got:?}"
        );
    }
}
