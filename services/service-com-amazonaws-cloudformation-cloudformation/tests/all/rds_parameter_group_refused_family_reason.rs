// SPDX-License-Identifier: CC0-1.0

//! What the `CREATE_FAILED` event of a parameter-group resource AMAZON RDS refused reports,
//! end to end over the awsQuery wire.
//!
//! RULE under test: **a resource provider reports a refused downstream call as the exception
//! its SDK raised: the quoted handler message is the owning service's OWN sentence — whose
//! variable parts come from the request and that service's state — followed, unaltered, by
//! that SDK's diagnostic of the call, naming the service as its SDK names it, the HTTP status
//! that service answered, the id of the refused call and how many attempts the SDK made at
//! it. CloudFormation closes that quote with the token of the resource request and the
//! `HandlerErrorCode` class the refusal falls in, and nothing of the downstream exception is
//! dropped on the way.**
//!
//! Why it matters: a client reads a rollback reason to recover WHICH service refused the
//! create and with WHAT HTTP status — rollback triage and automation that keys on the
//! `(Service: …, Status Code: …)` attribution. With the suffix dropped, the reason is an
//! unqualified sentence that cannot be attributed or classified.
//!
//! The rows differ along what the rule generalises over: WHICH parameter-group type of that
//! service failed (the instance-scoped one and its cluster-scoped sibling, whose owning API
//! addresses a group by its own member and refuses the family through its own call) and the
//! FORM of the family the declaration states (an engine this front door serves at a release
//! line it publishes none of, a token that names no engine at all, an invented token carrying
//! digits and hyphens) — since the quoted exception is composed the same way whichever type
//! and whichever value were refused. The control test is the same two types over a family the
//! service DOES publish: nothing refuses them, so they report no failure at all and the group
//! is really there.

use service_com_amazonaws_cloudformation_cloudformation::state::status;
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    assert_sdk_diagnostic_with_attempts, failed_resource_reason, quoted_and_class, xml_text,
};
use crate::stack_lifecycle::{
    create_stack, rds, resource_event_reason, router, settled_stack, wait_for_the_transition,
    REGION,
};

/// The SDK's own name for Amazon RDS, as the exception its SDK raises states it: that model's
/// `sdkId` (`RDS`) written as one word with a capital initial.
const RDS_SERVICE: &str = "Rds";

/// The status Amazon RDS answers for a declaration it will not take: `InvalidParameterValue`
/// is a client error of that front door
/// (`smithy_query(query="operation", operation="CreateDBParameterGroup")`).
const REFUSED_STATUS: u16 = 400;

/// The class a refusal of the REQUEST falls in — one of the model's `HandlerErrorCode` values.
const INVALID_REQUEST: &str = "InvalidRequest";

/// The statuses the stack's own events carry for a resource that failed and for one that was
/// created.
const CREATE_FAILED: &str = "CREATE_FAILED";
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The `awsQueryError` code Amazon RDS answers for a parameter group of either level it does
/// not hold — one code for both kinds, since both levels' describes model the same fault
/// shape.
const GROUP_NOT_FOUND: &str = "DBParameterGroupNotFound";

/// One parameter-group LEVEL, as the declaration spells it and as a client reads a group of
/// it back.
#[derive(Debug, Clone, Copy)]
struct Level {
    /// The resource type the row declares.
    resource_type: &'static str,
    /// The property the declaration names the group in, which is the API member that level
    /// addresses a group by.
    name_property: &'static str,
    /// The describe a client reads a group of this level back through, and the member it
    /// addresses it by.
    describe: &'static str,
    /// A family this front door really publishes for this level, which the control test
    /// deploys.
    published_family: &'static str,
}

/// The instance-scoped level: `AWS::RDS::DBParameterGroup`, whose group is the one a DB
/// instance's `DBParameterGroupName` names.
const INSTANCE_LEVEL: Level = Level {
    resource_type: "AWS::RDS::DBParameterGroup",
    name_property: "DBParameterGroupName",
    describe: "DescribeDBParameterGroups",
    published_family: "mysql8.0",
};

/// The cluster-scoped sibling: `AWS::RDS::DBClusterParameterGroup`, addressed by its own
/// member.
const CLUSTER_LEVEL: Level = Level {
    resource_type: "AWS::RDS::DBClusterParameterGroup",
    name_property: "DBClusterParameterGroupName",
    describe: "DescribeDBClusterParameterGroups",
    published_family: "aurora-mysql8.0",
};

/// One row: the level that fails, the family it declares and the stack it deploys.
struct Row {
    case: &'static str,
    level: Level,
    stack: &'static str,
    group: &'static str,
    /// The `Family` the declaration states, which no engine version of this front door
    /// belongs to.
    family: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "the instance-scoped level, an engine at a release line nothing publishes",
        level: INSTANCE_LEVEL,
        stack: "rds-family-instance-release",
        group: "rds-family-instance-release-group",
        family: "mysql99.0",
    },
    Row {
        case: "the instance-scoped level, a token that names no engine at all",
        level: INSTANCE_LEVEL,
        stack: "rds-family-instance-token",
        group: "rds-family-instance-token-group",
        family: "notanengineatall",
    },
    Row {
        case: "the cluster-scoped level, an aurora engine at a release line nothing publishes",
        level: CLUSTER_LEVEL,
        stack: "rds-family-cluster-release",
        group: "rds-family-cluster-release-group",
        family: "aurora-postgresql99",
    },
    Row {
        case: "the cluster-scoped level, an invented token carrying digits and hyphens",
        level: CLUSTER_LEVEL,
        stack: "rds-family-cluster-token",
        group: "rds-family-cluster-token-group",
        family: "no-such-parameter-group-family-9000",
    },
];

/// The template one row deploys: one parameter group of its level, named so the row can read
/// the group back through that service's own API, in the family the row states.
fn template(level: Level, group: &str, family: &str, description: &str) -> String {
    format!(
        r#"{{"Resources":{{"Params":{{"Type":"{}",
            "Properties":{{"{}":"{group}","Description":"{description}","Family":"{family}"}}
        }}}}}}"#,
        level.resource_type, level.name_property,
    )
}

/// The sentence Amazon RDS words for a family no engine version of this front door belongs
/// to: fixed text around the family taken verbatim from the request.
fn refusal_sentence(family: &str) -> String {
    format!("ParameterGroupFamily {family} is not a valid parameter group family")
}

/// Whether Amazon RDS holds a parameter group of `level` under `group`, answered from that
/// service's own describe — the HTTP status and the `awsQueryError` code it carries.
async fn group_in_rds(router: &MultiServiceRouter, level: Level, group: &str) -> (u16, String) {
    rds(router, level.describe, &[(level.name_property, group)]).await
}

#[tokio::test]
async fn a_refused_family_reports_the_services_sentence_and_its_sdks_diagnostic() {
    for row in ROWS {
        let case = row.case;
        let router = router();
        let body = template(row.level, row.group, row.family, "a refused probe group");
        let (code, created) = create_stack(&router, row.stack, &body, &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must answer 200, got {code} {created}"
        );
        // Polled for: the create's conclusion and the rollback a failed one owes are each due
        // at an instant this service records.
        let settled = settled_stack(&router, case, row.stack).await;
        assert_eq!(
            xml_text(&settled, "StackStatus").as_deref(),
            Some(status::ROLLBACK_COMPLETE),
            "case {case:?}: expected the refused create to roll the stack back, got {settled}"
        );

        let reason = failed_resource_reason(
            case,
            &router,
            REGION,
            row.stack,
            "Params",
            CREATE_FAILED,
        )
        .await;
        let (quoted, class) = quoted_and_class(case, &reason);

        // The quoted message OPENS with the owning service's own sentence, carrying the family
        // the declaration stated verbatim...
        let sentence = refusal_sentence(row.family);
        assert!(
            quoted.starts_with(&sentence),
            "case {case:?}: expected the quoted message to open with {sentence:?}, got {quoted:?}"
        );
        // ...and the SDK's diagnostic of the refused call follows it, nothing of it dropped:
        // Amazon RDS's SDK words the attempt-counting shape.
        assert_sdk_diagnostic_with_attempts(case, &quoted, RDS_SERVICE, REFUSED_STATUS);
        assert_eq!(
            class, INVALID_REQUEST,
            "case {case:?}: expected the {INVALID_REQUEST} class, got {class:?} in {reason:?}"
        );

        // The refusal was real: the declared group is not in that service afterwards.
        let (code, described) = group_in_rds(&router, row.level, row.group).await;
        assert_eq!(
            code, 404,
            "case {case:?}: expected {} to report no such group, got {code} {described}",
            row.level.describe
        );
        assert_eq!(
            xml_text(&described, "Code").as_deref(),
            Some(GROUP_NOT_FOUND),
            "case {case:?}: expected the {GROUP_NOT_FOUND} code, got {described}"
        );
    }
}

/// The control: the same two levels over a family that service DOES publish. Nothing refuses
/// them, so the resource records no failure reason at all and the group is really there.
#[tokio::test]
async fn a_published_family_reports_no_refusal_and_leaves_the_group_behind() {
    for (case, level, stack, group) in [
        (
            "the instance-scoped level over a published family",
            INSTANCE_LEVEL,
            "rds-family-instance-published",
            "rds-family-instance-published-group",
        ),
        (
            "the cluster-scoped level over a published family",
            CLUSTER_LEVEL,
            "rds-family-cluster-published",
            "rds-family-cluster-published-group",
        ),
    ] {
        let router = router();
        let body = template(
            level,
            group,
            level.published_family,
            "an accepted probe group",
        );
        let (code, created) = create_stack(&router, stack, &body, &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must answer 200, got {code} {created}"
        );
        wait_for_the_transition().await;

        let failed = resource_event_reason(&router, stack, "Params", CREATE_FAILED).await;
        assert!(
            failed.is_empty(),
            "case {case:?}: expected no refusal of a published family, got {failed:?}"
        );
        let created_event = resource_event_reason(&router, stack, "Params", CREATE_COMPLETE).await;
        assert!(
            created_event.is_empty() || !created_event.contains("(Service:"),
            "case {case:?}: expected no SDK diagnostic on a created resource, got \
             {created_event:?}"
        );

        let (code, described) = group_in_rds(&router, level, group).await;
        assert_eq!(
            code, 200,
            "case {case:?}: expected {} to hold the group, got {code} {described}",
            level.describe
        );
        assert_eq!(
            xml_text(&described, "DBParameterGroupFamily").as_deref(),
            Some(level.published_family),
            "case {case:?}: expected the declared family on the stored group, got {described}"
        );
    }
}
