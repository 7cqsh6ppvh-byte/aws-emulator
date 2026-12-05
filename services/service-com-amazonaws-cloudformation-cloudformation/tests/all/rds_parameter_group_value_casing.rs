// SPDX-License-Identifier: CC0-1.0

//! The CASE of a parameter value an `AWS::RDS::DBParameterGroup` (or its cluster-scoped
//! sibling) declares, end to end over the awsQuery wire: the stack deploys, and Amazon RDS
//! reports the value back exactly as the template spelled it.
//!
//! RULE: a declared value that names one of the values the group's engine family publishes for
//! the parameter — compared WITHOUT REGARD TO CASE — is admitted, and what the group keeps is
//! the spelling the request carried, so the parameter report answers that spelling verbatim. A
//! value that names none of the published ones in any case is still refused by the owning
//! service, which fails the resource and rolls the stack back.
//!
//! Why the case cannot decide it: a published `AllowedValues` entry names a word of an engine
//! setting, and one engine's words are published in lower case while another's are in upper
//! case — two settings of ONE family are published either way — so a declaration that differs
//! only in case names the same published value. Nothing in the model says otherwise:
//! `Parameter$ParameterValue` carries no case constraint (`smithy_query(query="shape",
//! shape="Parameter", model_path="services/service-com-amazonaws-rds-amazonrdsv19/\
//! smithy-model/com-amazonaws-rds-amazonrdsv19.json")`).
//!
//! The rows span what the rule generalises over: WHICH case a declaration spells a published
//! value in (upper, mixed and lower), WHETHER the published list itself is in lower or upper
//! case, which engine family publishes it, and WHICH group kind carries it (the
//! instance-scoped type and the cluster-scoped one, which reach Amazon RDS through their own
//! modify and their own parameter report). The second test is the other half of the rule: a
//! value no case of which is published is refused, and the refusal names the published list.

use smithy_server_runtime::MultiServiceRouter;

use crate::rds_stack_resources::group_settings;
use crate::stack_lifecycle::{
    create_stack, rds, resource_event_reason, router, settled_stack, xml_blocks, xml_text,
    xml_texts,
};

/// The logical id every template here declares its group under.
const LOGICAL_ID: &str = "ParamGroup";

/// The two group kinds a stack declares a parameter group as: each has its own resource type,
/// its own name member and its own parameter report, and the declared `Parameters` map reaches
/// Amazon RDS through the modify that kind publishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `AWS::RDS::DBParameterGroup` — the group a DB instance's `DBParameterGroupName` names.
    Instance,
    /// `AWS::RDS::DBClusterParameterGroup` — the group a DB cluster's
    /// `DBClusterParameterGroupName` names.
    Cluster,
}

impl Kind {
    fn resource_type(self) -> &'static str {
        match self {
            Self::Instance => "AWS::RDS::DBParameterGroup",
            Self::Cluster => "AWS::RDS::DBClusterParameterGroup",
        }
    }

    /// The member that kind's calls address the group by, which is also what its `Ref`
    /// returns.
    fn name_member(self) -> &'static str {
        match self {
            Self::Instance => "DBParameterGroupName",
            Self::Cluster => "DBClusterParameterGroupName",
        }
    }

    /// The report that answers the parameters of one group of that kind.
    fn parameters_describe(self) -> &'static str {
        match self {
            Self::Instance => "DescribeDBParameters",
            Self::Cluster => "DescribeDBClusterParameters",
        }
    }

    /// The report that publishes the engine family's own defaults at that kind's level, which
    /// is where this suite reads a published `AllowedValues` from rather than restating one.
    fn engine_defaults_describe(self) -> &'static str {
        match self {
            Self::Instance => "DescribeEngineDefaultParameters",
            Self::Cluster => "DescribeEngineDefaultClusterParameters",
        }
    }
}

/// One row: a group of `family` declaring `parameter` with the value `declared`, which names
/// one of the values that family publishes for it in the case the row spells.
struct Row {
    case: &'static str,
    kind: Kind,
    stack: &'static str,
    group: &'static str,
    family: &'static str,
    parameter: &'static str,
    declared: &'static str,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a published value declared in UPPER case, where the published list is lower",
            kind: Kind::Instance,
            stack: "pg-casing-upper",
            group: "pg-casing-upper-group",
            family: "mysql8.0",
            parameter: "binlog_row_image",
            declared: "FULL",
        },
        Row {
            case: "another of the published values declared in MIXED case",
            kind: Kind::Instance,
            stack: "pg-casing-mixed",
            group: "pg-casing-mixed-group",
            family: "mysql8.0",
            parameter: "binlog_row_image",
            declared: "Minimal",
        },
        Row {
            case: "a published value declared in LOWER case, where the published list is upper",
            kind: Kind::Instance,
            stack: "pg-casing-lower",
            group: "pg-casing-lower-group",
            family: "mysql8.0",
            parameter: "binlog_row_metadata",
            declared: "full",
        },
        Row {
            case: "another engine family's published value, declared in upper case",
            kind: Kind::Instance,
            stack: "pg-casing-postgres",
            group: "pg-casing-postgres-group",
            family: "postgres17",
            parameter: "log_statement",
            declared: "DDL",
        },
        Row {
            case: "the CLUSTER-scoped kind, through its own modify and its own report",
            kind: Kind::Cluster,
            stack: "pg-casing-cluster",
            group: "pg-casing-cluster-group",
            family: "aurora-mysql8.0",
            parameter: "binlog_format",
            declared: "row",
        },
    ]
}

/// The template a row deploys: one parameter group of `kind`, declaring the one parameter
/// under test, under the name the case reads its group back by.
fn template(kind: Kind, group: &str, family: &str, parameter: &str, declared: &str) -> String {
    serde_json::json!({
        "Resources": {
            LOGICAL_ID: {
                "Type": kind.resource_type(),
                "Properties": {
                    kind.name_member(): group,
                    "Description": "a parameter-value casing probe",
                    "Family": family,
                    "Parameters": {parameter: declared},
                },
            }
        },
        "Outputs": {"Group": {"Value": {"Ref": LOGICAL_ID}}},
    })
    .to_string()
}

/// Deploy `body` as `stack` and answer the status it settled in, polled for: a stack's
/// terminal status is due at an instant this service records.
async fn settled_status(router: &MultiServiceRouter, case: &str, stack: &str, body: &str) -> String {
    let (code, answered) = create_stack(router, stack, body, &[]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: CreateStack must answer 200, got {code} {answered}"
    );
    let settled = settled_stack(router, case, stack).await;
    xml_text(&settled, "StackStatus").unwrap_or_default()
}

/// The `AllowedValues` the family `family` publishes for `parameter` at this kind's level,
/// read through that kind's engine-default report as a client reads it — so this suite
/// restates no published list of its own.
async fn published_allowed_values(
    router: &MultiServiceRouter,
    case: &str,
    kind: Kind,
    family: &str,
    parameter: &str,
) -> String {
    let (code, body) = rds(
        router,
        kind.engine_defaults_describe(),
        &[("DBParameterGroupFamily", family)],
    )
    .await;
    assert_eq!(
        code, 200,
        "case {case:?}: {}({family}) must answer 200, got {code} {body}",
        kind.engine_defaults_describe()
    );
    xml_blocks(&body, "Parameter")
        .into_iter()
        .find(|entry| xml_text(entry, "ParameterName").as_deref() == Some(parameter))
        .and_then(|entry| xml_text(&entry, "AllowedValues"))
        .unwrap_or_else(|| {
            panic!("case {case:?}: {family} must publish an AllowedValues for {parameter}")
        })
}

#[tokio::test]
async fn a_declared_parameter_value_deploys_in_any_case_and_is_reported_as_declared() {
    for row in rows() {
        let case = row.case;
        let router = router();
        let body = template(row.kind, row.group, row.family, row.parameter, row.declared);
        let settled = settled_status(&router, case, row.stack, &body).await;
        if settled != "CREATE_COMPLETE" {
            let reason = resource_event_reason(&router, row.stack, LOGICAL_ID, "CREATE_FAILED")
                .await;
            panic!(
                "case {case:?}: a value the family publishes must deploy whatever its case, got \
                 {settled:?} (reason {reason:?})"
            );
        }

        // The declared value names one of the published ones, whatever its case...
        let published =
            published_allowed_values(&router, case, row.kind, row.family, row.parameter).await;
        assert!(
            published
                .split(',')
                .any(|allowed| allowed.trim().eq_ignore_ascii_case(row.declared)),
            "case {case:?}: {:?} must name one of the published values {published:?}",
            row.declared
        );
        // ...and what the group KEEPS is the spelling the template declared, which is what the
        // caller's own parameter report answers.
        let (code, reported_body, reported) = group_settings(
            &router,
            row.kind.parameters_describe(),
            row.kind.name_member(),
            row.group,
        )
        .await;
        assert_eq!(
            code,
            200,
            "case {case:?}: {}({}) must answer 200, got {code} {reported_body}",
            row.kind.parameters_describe(),
            row.group
        );
        let held = reported
            .iter()
            .find(|(name, _)| name == row.parameter)
            .map(|(_, value)| value.clone());
        assert_eq!(
            held.as_deref(),
            Some(row.declared),
            "case {case:?}: expected {} to carry the declared spelling, got {held:?} out of \
             {reported:?}",
            row.parameter
        );

        // ...and the stack publishes the group it really wrote.
        let referenced = xml_texts(&settled_stack(&router, case, row.stack).await, "OutputValue");
        assert_eq!(
            referenced,
            vec![row.group.to_string()],
            "case {case:?}: expected Ref to return the declared group name, got {referenced:?}"
        );
    }
}

/// The other half of the rule: a value NO case of which the family publishes is refused by the
/// owning service, so the resource fails with that service's own sentence — naming the value,
/// the parameter and the published list — and the stack rolls back.
#[tokio::test]
async fn a_value_outside_the_published_list_is_still_refused_whatever_its_case() {
    // (case, a value no case of which `binlog_row_image` publishes)
    let rows: [(&str, &str); 3] = [
        ("a lower-case word outside the published list", "fully"),
        ("an upper-case word outside the published list", "FULLY"),
        ("a published value with a character added", "full1"),
    ];
    let kind = Kind::Instance;
    let family = "mysql8.0";
    let parameter = "binlog_row_image";

    for (index, (case, declared)) in rows.into_iter().enumerate() {
        let router = router();
        let stack = format!("pg-casing-refused-{index}");
        let group = format!("pg-casing-refused-{index}-group");
        let body = template(kind, &group, family, parameter, declared);
        let settled = settled_status(&router, case, &stack, &body).await;
        assert_eq!(
            settled, "ROLLBACK_COMPLETE",
            "case {case:?}: a value outside the published list must roll the stack back, got \
             {settled:?}"
        );

        let reason = resource_event_reason(&router, &stack, LOGICAL_ID, "CREATE_FAILED").await;
        let published = published_allowed_values(&router, case, kind, family, parameter).await;
        let expected = format!(
            "Invalid parameter value: {declared} for: {parameter} allowed values are: {published}"
        );
        assert!(
            reason.contains(&expected),
            "case {case:?}: expected the failure to carry {expected:?}, got {reason:?}"
        );
    }
}
