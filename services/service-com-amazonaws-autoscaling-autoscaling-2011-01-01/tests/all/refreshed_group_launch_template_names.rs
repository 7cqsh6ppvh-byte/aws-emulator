// SPDX-License-Identifier: CC0-1.0

//! The launch template a group reports after an instance refresh names the template BOTH
//! ways.
//!
//! RULE: "conditional: you must specify either a `LaunchTemplateId` or a
//! `LaunchTemplateName`" (`smithy_query(query="doc",shape="LaunchTemplateSpecification")`), so
//! a caller states ONE of them and Amazon EC2 Auto Scaling resolves the other against the
//! account's own launch templates: every launch-template specification a GROUP carries is
//! reported with the id, the name and the version it resolved to. A specification that reaches
//! the group through an instance refresh's `DesiredConfiguration` — "the desired configuration
//! for the instance refresh … when you successfully complete an instance refresh, the desired
//! configuration is applied to the Auto Scaling group"
//! (`smithy_query(query="doc",shape="StartInstanceRefreshType",member="DesiredConfiguration")`)
//! — is the group's launch source once the refresh has succeeded, and so is reported the same
//! way as one a create or an update wrote.
//!
//! The table spans what the rule generalises over: which half of the specification the
//! desired configuration states (the id, the name) and where it carries that specification
//! (the configuration's own `LaunchTemplate`, the launch template of its
//! `MixedInstancesPolicy`). A refresh replaces the group's instances one at a time on a
//! clock, so the table is kept to the rows that span the rule rather than every combination
//! of them.
//!
//! Nothing here waits for a span: the refresh's steps are owed on a clock, so the suite looks
//! again until the refresh has succeeded.

use std::time::{Duration, Instant};

use smithy_server_runtime::MultiServiceRouter;

use crate::support::{
    borrowed, create_launch_template, ec2_query, emulator, element_body, p, query, seed_subnets,
    tag_value,
};

/// How long a refresh here is watched before it is called a failure.
const DEADLINE: Duration = Duration::from_secs(120);

/// How long one look waits before looking again.
const LOOK_AGAIN: Duration = Duration::from_millis(20);

/// The launch template every group here launches from, and whose second version the refresh
/// moves the group to.
const TEMPLATE: &str = "lt-refresh-names";

/// The terminal `Status` of a refresh that finished its work, spelled as the model's own
/// `InstanceRefreshStatus` enum spells it
/// (`smithy_query(query="shape",shape="InstanceRefreshStatus")`).
const SUCCESSFUL: &str = "Successful";

/// Add one more version to the template and answer the version number Amazon EC2 minted.
async fn add_version(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let (status, body) = ec2_query(
        router,
        "CreateLaunchTemplateVersion",
        &[
            p("LaunchTemplateName", name),
            p("LaunchTemplateData.ImageId", "ami-0123456789abcdef0"),
            p("LaunchTemplateData.InstanceType", "t3.small"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateLaunchTemplateVersion expected 200, got {status}: {body}"
    );
    let version = tag_value(&body, "versionNumber");
    assert!(
        !version.is_empty(),
        "case {case:?}: CreateLaunchTemplateVersion must report the version it minted, got {body}"
    );
    version
}

/// The launch-template specification one group reports under `carrier`, as
/// `(id, name, version)`; each member is `""` when the group reports it absent.
async fn reported_specification(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    carrier: Carrier,
) -> (String, String, String) {
    let (status, body) = query(
        router,
        "DescribeAutoScalingGroups",
        &[("AutoScalingGroupNames.member.1", group)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeAutoScalingGroups expected 200, got {status}: {body}"
    );
    // The GROUP's own element, not one of its instances': a member reports the specification
    // it was launched from under the same element names.
    let group_body = element_body(&body, "member").unwrap_or(&body);
    let projected = match carrier {
        Carrier::Own => element_body(group_body, "LaunchTemplate").unwrap_or(""),
        Carrier::MixedPolicy => element_body(group_body, "MixedInstancesPolicy")
            .and_then(|policy| element_body(policy, "LaunchTemplateSpecification"))
            .unwrap_or(""),
    };
    (
        tag_value(projected, "LaunchTemplateId"),
        tag_value(projected, "LaunchTemplateName"),
        tag_value(projected, "Version"),
    )
}

/// Look again until the refresh `refresh_id` of `group` has succeeded.
async fn refresh_succeeded(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    refresh_id: &str,
) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (status, body) = query(
            router,
            "DescribeInstanceRefreshes",
            &[
                ("AutoScalingGroupName", group),
                ("InstanceRefreshIds.member.1", refresh_id),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeInstanceRefreshes expected 200, got {status}: {body}"
        );
        if tag_value(&body, "Status") == SUCCESSFUL {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the refresh {refresh_id} never succeeded, last read {body}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Where the desired configuration carries its launch-template specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Carrier {
    /// `DesiredConfiguration.LaunchTemplate`.
    Own,
    /// The launch template of `DesiredConfiguration.MixedInstancesPolicy`.
    MixedPolicy,
}

impl Carrier {
    /// The request-parameter prefix the specification's members are carried under.
    fn prefix(self) -> &'static str {
        match self {
            Self::Own => "DesiredConfiguration.LaunchTemplate",
            Self::MixedPolicy => "DesiredConfiguration.MixedInstancesPolicy.LaunchTemplate.\
                                  LaunchTemplateSpecification",
        }
    }
}

/// Which half of the specification the desired configuration states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Named {
    /// `LaunchTemplateId` alone, so the NAME is the half the service resolves.
    Id,
    /// `LaunchTemplateName` alone, so the ID is the half it resolves.
    Name,
}

/// One row of the refreshed-source table.
struct Row {
    case: &'static str,
    carrier: Carrier,
    named: Named,
}

/// RULE: once the refresh has applied its desired configuration, the group's `LaunchTemplate`
/// reports the id, the name and the version of the template it now launches from.
#[tokio::test]
async fn a_refreshed_group_reports_both_halves_of_its_launch_template() {
    let rows = [
        Row {
            case: "the configuration's own launch template, by id, at the version it minted",
            carrier: Carrier::Own,
            named: Named::Id,
        },
        Row {
            case: "the configuration's own launch template, by name, at the version it minted",
            carrier: Carrier::Own,
            named: Named::Name,
        },
        Row {
            case: "the launch template of the configuration's mixed instances policy, by name",
            carrier: Carrier::MixedPolicy,
            named: Named::Name,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let (router, engine) = emulator();
        let subnet = seed_subnets(&engine, 1)
            .first()
            .expect("one seeded subnet")
            .clone();
        let (template_id, first_version) = create_launch_template(&router, TEMPLATE).await;
        let group = format!("asg-refresh-names-{index}");
        let create = vec![
            p("AutoScalingGroupName", group.clone()),
            p("LaunchTemplate.LaunchTemplateName", TEMPLATE),
            p("LaunchTemplate.Version", first_version.clone()),
            p("MinSize", "1"),
            p("MaxSize", "1"),
            p("DesiredCapacity", "1"),
            p("VPCZoneIdentifier", subnet.id.clone()),
        ];
        let (status, body) = query(&router, "CreateAutoScalingGroup", &borrowed(&create)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateAutoScalingGroup expected 200, got {status}: {body}"
        );

        let version = add_version(&router, case, TEMPLATE).await;
        let prefix = row.carrier.prefix();
        let mut refresh = vec![p("AutoScalingGroupName", group.clone())];
        match row.named {
            Named::Id => refresh.push(p(
                &format!("{prefix}.LaunchTemplateId"),
                template_id.clone(),
            )),
            Named::Name => refresh.push(p(&format!("{prefix}.LaunchTemplateName"), TEMPLATE)),
        }
        refresh.push(p(&format!("{prefix}.Version"), version.clone()));        let (status, body) = query(&router, "StartInstanceRefresh", &borrowed(&refresh)).await;
        assert_eq!(
            status, 200,
            "case {case:?}: StartInstanceRefresh expected 200, got {status}: {body}"
        );
        let refresh_id = tag_value(&body, "InstanceRefreshId");
        assert!(
            !refresh_id.is_empty(),
            "case {case:?}: StartInstanceRefresh must report the refresh's id, got {body}"
        );
        refresh_succeeded(&router, case, &group, &refresh_id).await;

        let (reported_id, reported_name, reported_version) =
            reported_specification(&router, case, &group, row.carrier).await;
        assert_eq!(
            reported_id, template_id,
            "case {case:?}: expected the group to report the template's id {template_id:?}, got \
             {reported_id:?}"
        );
        assert_eq!(
            reported_name, TEMPLATE,
            "case {case:?}: expected the group to report the template's name {TEMPLATE:?}, got \
             {reported_name:?}"
        );
        assert_eq!(
            reported_version, version,
            "case {case:?}: expected the group to report the version the configuration named, \
             got {reported_version:?}"
        );
    }
}
