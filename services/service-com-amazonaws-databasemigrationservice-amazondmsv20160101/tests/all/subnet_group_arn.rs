// SPDX-License-Identifier: CC0-1.0

//! The ARN a replication subnet group reports for itself.
//!
//! The rule under test: a DMS resource reports its own ARN on every answer that carries
//! the resource, composed from the Region the request was signed for, the account the
//! emulator serves and the resource's own identifier — for a replication subnet group,
//! `arn:aws:dms:<region>:<account>:subgrp:<identifier>`, with the identifier as the group
//! is STORED ("This value is stored as a lowercase string",
//! `CreateReplicationSubnetGroup$ReplicationSubnetGroupIdentifier`). It is derived from
//! the record rather than minted per call, so the create's answer, a describe of the same
//! group and a later reading all carry the one value.
//!
//! The ARN's fixed parts — the `arn:aws:dms` prefix and the `subgrp` resource type — are
//! what the recorded `CreateReplicationSubnetGroup` response carries; its variable parts
//! are the segments of the general ARN layout
//! `arn:<partition>:<service>:<region>:<account-id>:<resource-type>:<resource-id>`. The
//! member itself is absent from the model snapshot and is declared from this crate's
//! overlay model (`smithy-model/local-additions.json`, see
//! `smithy-model/LOCAL-ADDITIONS.md`).
//!
//! The rows span what the rule generalises over: the case, alphabet and length of the
//! identifier (the longest the member doc allows included), the Region the create is
//! signed for, how many subnets the group holds, and where the group is read back from.
//! Nothing here reaches into either store: a subnet exists only because EC2 answered for
//! it, and a group's ARN is only ever read off a DMS answer.

use serde_json::{json, Value};
use service_com_amazonaws_databasemigrationservice_amazondmsv20160101::state::SUBNET_GROUP_IDENTIFIER_MAX_LEN;

use crate::migration_task_slice::{text, Emulator, ACCOUNT, REGION};
use crate::subnet_group_handle::{create_group, create_group_in, create_network};
use crate::subnet_group_placement::delete;

/// The ARN the group stored under `identifier` must report when its create was signed for
/// `region`: the layout above, over the `dms` service segment, the [`ACCOUNT`] every ARN
/// this emulator mints carries, the `subgrp` resource type and the stored identifier.
///
/// Built here from the request's own inputs rather than taken from the service, so the
/// assertion is independent of how the handler composes the value.
pub(crate) fn expected_arn(region: &str, identifier: &str) -> String {
    format!(
        "arn:aws:dms:{region}:{ACCOUNT}:subgrp:{}",
        identifier.to_lowercase()
    )
}

/// The ARN the group at `/ReplicationSubnetGroups/<n>` of a describe reports for
/// `identifier`, or a marker naming its absence.
fn described_arn(described: &Value, identifier: &str) -> String {
    described
        .pointer("/ReplicationSubnetGroups")
        .and_then(Value::as_array)
        .and_then(|groups| {
            groups.iter().find(|group| {
                text(group, "/ReplicationSubnetGroupIdentifier") == identifier.to_lowercase()
            })
        })
        .map(|group| text(group, "/ReplicationSubnetGroupArn"))
        .unwrap_or_else(|| "<no such group>".to_string())
}

/// One identifier the rule is asserted over: `(case, identifier)`.
///
/// The alphabet and the length are the ones the member doc publishes: "Must contain no
/// more than 255 alphanumeric characters, periods, underscores, or hyphens ... Example:
/// mySubnetgroup" (`CreateReplicationSubnetGroup$ReplicationSubnetGroupIdentifier`).
fn identifier_rows() -> Vec<(&'static str, String)> {
    vec![
        ("the example the member doc gives", "mySubnetgroup".to_string()),
        ("already lower case", "sng-arn-plain".to_string()),
        ("upper case throughout", "SNG-ARN-UPPER".to_string()),
        ("mixed case, periods and underscores", "Sng.Arn_Mixed-1".to_string()),
        ("digits only", "20260101".to_string()),
        ("a single character", "s".to_string()),
        (
            "the longest identifier the doc allows",
            "a".repeat(SUBNET_GROUP_IDENTIFIER_MAX_LEN),
        ),
    ]
}

#[tokio::test]
async fn a_group_reports_its_own_subgrp_arn_on_every_reading() {
    let (emulator, ec2, _iam) = Emulator::with_network();
    let network = create_network(&ec2).await;
    // Two rows' worth of subnet lists, so the ARN is asserted over groups of different
    // sizes as well: the ARN names the GROUP, not its contents.
    let pair: Vec<String> = network
        .ipv4_only
        .iter()
        .take(2)
        .map(|subnet| subnet.id.clone())
        .collect();
    let trio: Vec<String> = network
        .dual
        .iter()
        .map(|subnet| subnet.id.clone())
        .collect();

    for (index, (case, identifier)) in identifier_rows().into_iter().enumerate() {
        let subnet_ids = if index % 2 == 0 { &pair } else { &trio };
        let expected = expected_arn(REGION, &identifier);

        let created = create_group(&emulator, case, &identifier, subnet_ids).await;
        assert_eq!(
            text(&created, "/ReplicationSubnetGroupArn"),
            expected,
            "case {case:?}: expected the create to answer the group's own ARN, got \
             {created}"
        );

        // The ROUND TRIP: the same group read back through the implemented describe
        // reports the same ARN, because both read it off the one record.
        let described = emulator
            .ok(
                case,
                "DescribeReplicationSubnetGroups",
                &json!({
                    "Filters": [{
                        "Name": "replication-subnet-group-id",
                        "Values": [identifier.to_lowercase()],
                    }],
                }),
            )
            .await;
        assert_eq!(
            described_arn(&described, &identifier),
            expected,
            "case {case:?}: expected the describe to report the ARN the create answered, \
             got {described}"
        );

        // Derived from the record, not minted per call: the group deleted and created
        // again under the same identifier reports the same ARN.
        let (status, code) = delete(&emulator, &identifier).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the group to be deletable, got {status} {code}"
        );
        let again = create_group(&emulator, case, &identifier, subnet_ids).await;
        assert_eq!(
            text(&again, "/ReplicationSubnetGroupArn"),
            expected,
            "case {case:?}: expected a re-created group to report the same ARN, got {again}"
        );
        let (status, code) = delete(&emulator, &identifier).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the re-created group to be deletable, got {status} \
             {code}"
        );
    }
}

/// Two default subnets of `region`, in two distinct Availability Zones — enough coverage
/// for a replication subnet group — read off the network the account has held in that
/// Region since it existed.
async fn default_subnet_pair(ec2: &::aws_sdk_ec2::Client, region: &str) -> Vec<String> {
    let subnets = ec2
        .describe_subnets()
        .send()
        .await
        .unwrap_or_else(|error| panic!("setup: EC2 must report {region}'s subnets: {error:?}"))
        .subnets()
        .to_vec();
    let mut zones: Vec<String> = Vec::new();
    let mut picked: Vec<String> = Vec::new();
    for subnet in &subnets {
        let zone = subnet.availability_zone().unwrap_or_default().to_string();
        if zones.contains(&zone) {
            continue;
        }
        zones.push(zone);
        picked.push(subnet.subnet_id().unwrap_or_default().to_string());
        if picked.len() == 2 {
            break;
        }
    }
    assert_eq!(
        picked.len(),
        2,
        "setup: expected {region} to hold subnets in at least two zones, got {subnets:?}"
    );
    picked
}

#[tokio::test]
async fn the_arn_carries_the_region_the_create_was_signed_for() {
    let (emulator, _ec2, _iam) = Emulator::with_network();

    // Regions of the commercial partition, spanning three of its geographies. The Region
    // comes from the request's SigV4 credential scope, and each one's subnets are its own,
    // so every row resolves against the network of the Region it is signed for.
    for region in ["us-east-1", "us-west-2", "eu-central-1", "ap-southeast-2"] {
        let case = region;
        let ec2 = emulator.ec2_in(region);
        let subnet_ids = default_subnet_pair(&ec2, region).await;
        let identifier = format!("sng-arn-{region}");
        let expected = expected_arn(region, &identifier);

        let created = create_group_in(&emulator, case, region, &identifier, &subnet_ids).await;
        assert_eq!(
            text(&created, "/ReplicationSubnetGroupArn"),
            expected,
            "case {case:?}: expected the ARN to carry the Region the create was signed \
             for, got {created}"
        );

        let described = emulator
            .ok_in_region(case, region, "DescribeReplicationSubnetGroups", &json!({}))
            .await;
        assert_eq!(
            described_arn(&described, &identifier),
            expected,
            "case {case:?}: expected the describe to report the ARN the create answered, \
             got {described}"
        );
    }
}
