// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for WHERE the resource-identifier gate sits in the order this service
//! chooses a refusal, for every operation that has a rule of its own about the request
//! BODY.
//!
//! The rule under test, in three steps:
//!
//! 1. A request that breaks a rule on its own BODY — a value the caller sent, judged
//!    against nothing else — is refused for that body, with the same answer whatever ARN
//!    sits beside it: a live resource of this endpoint, an ARN this region holds no record
//!    under, an ARN whose resource type the member does not name, or an ARN of another
//!    region.
//! 2. A body this service MAY persist leaves the resource-identifier gate to answer, so an
//!    ARN of another region and one of a type the member does not name take this service's
//!    one answer for that condition (`ValidationException` at HTTP 400 with `ErrorCode`
//!    `InvalidResourceARN` and the sentence for the way the ARN failed).
//! 3. Only past that gate is the STORE asked anything, so a missing resource — and a
//!    precondition judged against a stored record — is never the answer for an ARN this
//!    endpoint can identify no resource by.
//!
//! Nothing is read or written by any refused call in any of the three steps, which the
//! whole-store snapshot asserts.
//!
//! The sibling `tag_rules_precede_the_resource_lookup` pins step 1 for the tagging
//! operations over the space of offending tag pairs; `region_scope_is_an_arn_validation_fault`
//! pins step 3 for the operations whose precondition the store decides. This suite spans the
//! OPERATIONS: every one of this service's operations that has both a body rule of its own
//! and an ARN member — the tag pairs of `TagResource`, the AWS half of a
//! `PutHypervisorPropertyMappings` mapping, the intervals of a
//! `PutBandwidthRateLimitSchedule` schedule against one another, and the two alternative day
//! members of a `PutMaintenanceStartTime` window — crossed with the four ways an ARN beside
//! such a body can stand to this endpoint, and crossed again with each resource type the
//! member in question does not name.
//!
//! Every case drives a real `POST /` awsJson1_0 request through the `MultiServiceRouter` —
//! the harness of `gateway_lifecycle` — so what is asserted is the wire behaviour.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_backupgateway_backuponpremises_v20210101 as backup_gateway;

use backup_gateway::state::{
    BANDWIDTH_RATE_LIMIT_SCHEDULE_INVALID, GATEWAY_NOT_FOUND, GATEWAY_OUT_OF_DATE,
    HYPERVISOR_NOT_FOUND, MAINTENANCE_START_TIME_INVALID,
};

use crate::gateway_lifecycle::{
    build_engine, build_router, call, create, never_created_arn, Reply, REGION,
};
use crate::gateway_server_association::{arn_of, associate, import, message_of};
use crate::hypervisor_configuration_test::store_snapshot;

/// The region none of the records below were minted in, so an ARN of it identifies no
/// resource at the endpoint these requests are addressed to.
const ANOTHER_REGION: &str = "eu-west-1";

/// The sentence this service states for an ARN whose REGION segment is not the one the
/// request was addressed to, and the one for an ARN whose RESOURCE TYPE is not a kind the
/// member that carried it names — both paired with `ValidationException` at 400 and
/// `ErrorCode` `InvalidResourceARN` (`region_scope_is_an_arn_validation_fault`). Written out
/// rather than read off the crate, so what is asserted does not depend on the code under
/// test.
const OUT_OF_REGION_MESSAGE: &str = "The resource does not belong to the region.";
const UNEXPECTED_TYPE_MESSAGE: &str = "The resource does not have the expected type.";

/// The `ErrorCode` this service answers an ARN it can identify no resource by with.
const INVALID_RESOURCE_ARN: &str = "InvalidResourceARN";

/// The sentences this service states for a resource it looked for and missed — the answer
/// only an ARN that got PAST the identifier gate can earn
/// (`missing_resource_refusal_is_one_answer`). Written out for the same reason the two
/// above it are.
const GATEWAY_NOT_FOUND_MESSAGE: &str = "The specified gateway was not found.";
const HYPERVISOR_NOT_FOUND_MESSAGE: &str = "The hypervisor is not found.";

/// What one answer said, reduced to the parts a client branches on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Answer {
    status: u16,
    /// The awsJson error discriminator, namespace stripped.
    shape: Option<String>,
    /// The `ErrorCode` member of the modelled error shape, absent where it states none.
    error_code: Option<String>,
    message: String,
}

fn answer_of(reply: &Reply) -> Answer {
    Answer {
        status: reply.status,
        shape: reply.code.clone(),
        error_code: reply.str_at("/ErrorCode").map(str::to_string),
        message: message_of(reply),
    }
}

/// An ARN of this service naming `resource_type`/`id` in `region` — spelled out here rather
/// than taken from the crate, so what is asserted does not depend on the code that mints
/// one: `arn:aws:backup-gateway:<region>:<account>:<type>/<id>`
/// (`smithy_query(query="shape",shape="GatewayArn")`).
fn arn_in(region: &str, resource_type: &str, id: &str) -> String {
    format!(
        "arn:aws:backup-gateway:{region}:{}:{resource_type}/{id}",
        engine::EMULATOR_ACCOUNT_ID
    )
}

/// A resource id of the form this service mints for `resource_type`, for an ARN nothing was
/// ever stored under. Well inside the modelled pattern's `[a-zA-Z-0-9]+`, so every ARN
/// below reaches a handler rather than the boundary validator.
fn absent_id(resource_type: &str) -> String {
    let prefix = match resource_type {
        "gateway" => "bgw",
        "hypervisor" => "hv",
        "vm" => "vm",
        // A resource type this service does not mint at all keeps the shape of the others.
        other => &other[..2],
    };
    format!("{prefix}-0000000000000777")
}

/// Which kind of resource the live reference ARN of a case is: the resource an operation's
/// ARN member names, so that the answer every other row is compared with is the one a
/// request naming a REAL resource gets.
#[derive(Debug, Clone, Copy)]
enum Live {
    Gateway,
    Hypervisor,
}

/// One operation that has a rule about its own request body beside an ARN member.
struct BodyRule {
    /// The operation, as `X-Amz-Target` names it.
    operation: &'static str,
    /// The member that carries one of this service's resource ARNs.
    arn_member: &'static str,
    /// The resource the ARN member names, for the live reference row.
    live: Live,
    /// The resource type an ARN of this service spells for that kind.
    live_resource_type: &'static str,
    /// Every member besides the ARN, carrying a body that breaks ONE rule of the request
    /// itself.
    offending: Value,
    /// The `ErrorCode` the body refusal states, where that refusal states one: the two tag
    /// rules name the member and the value instead (`refusal_names_the_member_one_way`).
    offending_code: Option<&'static str>,
    /// Every member besides the ARN, carrying a body this service may persist.
    acceptable: Value,
    /// The `ErrorCode` and the sentence of the missing-resource refusal an acceptable body
    /// earns for an in-region ARN of a kind the member names that nothing was stored under.
    missing_code: &'static str,
    missing_message: &'static str,
    /// The resource types of this region the member does NOT name.
    wrong_types: &'static [&'static str],
}

/// An `IamRoleArn` of this account, inside the modelled pattern
/// `^arn:(aws|aws-cn|aws-us-gov):iam::([0-9]+):role/(\S+)$` with
/// `@length(min: 20, max: 2048)` (`smithy_query(query="shape",shape="IamRoleArn")`).
fn role_arn() -> String {
    format!(
        "arn:aws:iam::{}:role/backup-gateway-precedence",
        engine::EMULATOR_ACCOUNT_ID
    )
}

/// One `VmwareToAwsTagMapping`, every member inside its modelled bounds
/// (`smithy_query(query="shape",shape="VmwareToAwsTagMapping")`).
fn mapping(aws_tag_key: &str, aws_tag_value: &str) -> Value {
    json!({
        "VmwareCategory": "department",
        "VmwareTagName": "finance",
        "AwsTagKey": aws_tag_key,
        "AwsTagValue": aws_tag_value,
    })
}

/// One `BandwidthRateLimitInterval`, every member inside its modelled bounds
/// (`smithy_query(query="shape",shape="BandwidthRateLimitInterval")`: the rate limit's
/// `@range(min: 51200, …)`, the hours' `0..23`, the minutes' `0..59` and `DaysOfWeek`'s
/// `@length(min: 1, max: 7)`).
fn interval(
    start_hour: i32,
    start_minute: i32,
    end_hour: i32,
    end_minute: i32,
    days: &[i32],
) -> Value {
    json!({
        "StartHourOfDay": start_hour,
        "StartMinuteOfHour": start_minute,
        "EndHourOfDay": end_hour,
        "EndMinuteOfHour": end_minute,
        "DaysOfWeek": days,
        "AverageUploadRateLimitInBitsPerSec": 51_200,
    })
}

/// Every operation of this service that has a rule about its own request body, with a body
/// that breaks that rule and one that breaks nothing.
///
/// Each offending body satisfies every constraint the model declares — so the boundary
/// validator cannot have refused it before the handler ran — and breaks exactly one of the
/// rules the model states only in prose (`crate::state`'s `validate_tags`,
/// `validate_tag_mappings`, `bandwidth_rate_limit_schedule_violation`) or one the model
/// cannot express at all (a maintenance window is weekly or monthly, never both).
fn body_rules() -> Vec<BodyRule> {
    vec![
        BodyRule {
            operation: "TagResource",
            arn_member: "ResourceARN",
            live: Live::Gateway,
            live_resource_type: "gateway",
            // A tag key may not start with the reserved prefix: "The key can't start with
            // `aws:`" (`smithy_query(query="doc",shape="Tag",member="Key")`).
            offending: json!({ "Tags": [{ "Key": "aws:owner", "Value": "platform" }] }),
            offending_code: None,
            acceptable: json!({ "Tags": [{ "Key": "Owner", "Value": "platform" }] }),
            missing_code: GATEWAY_NOT_FOUND,
            missing_message: GATEWAY_NOT_FOUND_MESSAGE,
            // This one member names ANY of the three kinds this service mints, so the only
            // way its resource type can be wrong is a kind this service does not have.
            wrong_types: &["appliance"],
        },
        BodyRule {
            operation: "PutHypervisorPropertyMappings",
            arn_member: "HypervisorArn",
            live: Live::Hypervisor,
            live_resource_type: "hypervisor",
            // `AwsTagValue` targets the very `TagValue` shape a resource tag's value does,
            // and "Spaces are not allowed in tag values" (the `Tag` shape's own doc).
            offending: json!({
                "VmwareToAwsTagMappings": [mapping("Department", "two words")],
                "IamRoleArn": role_arn(),
            }),
            offending_code: None,
            acceptable: json!({
                "VmwareToAwsTagMappings": [mapping("Department", "finance")],
                "IamRoleArn": role_arn(),
            }),
            missing_code: HYPERVISOR_NOT_FOUND,
            missing_message: HYPERVISOR_NOT_FOUND_MESSAGE,
            wrong_types: &["gateway", "vm", "appliance"],
        },
        BodyRule {
            operation: "PutBandwidthRateLimitSchedule",
            arn_member: "GatewayArn",
            live: Live::Gateway,
            live_resource_type: "gateway",
            // Two intervals sharing a day of the week and a minute of it: no minute of any
            // day may carry two rate limits.
            offending: json!({
                "BandwidthRateLimitIntervals": [
                    interval(9, 0, 17, 59, &[1]),
                    interval(10, 0, 12, 0, &[1]),
                ],
            }),
            offending_code: Some(BANDWIDTH_RATE_LIMIT_SCHEDULE_INVALID),
            acceptable: json!({
                "BandwidthRateLimitIntervals": [interval(9, 0, 17, 59, &[1])],
            }),
            missing_code: GATEWAY_NOT_FOUND,
            missing_message: GATEWAY_NOT_FOUND_MESSAGE,
            wrong_types: &["hypervisor", "vm", "appliance"],
        },
        BodyRule {
            operation: "PutMaintenanceStartTime",
            arn_member: "GatewayArn",
            live: Live::Gateway,
            live_resource_type: "gateway",
            // A maintenance window is weekly or monthly, so naming both day members states
            // no window this service can keep.
            offending: json!({
                "HourOfDay": 3,
                "MinuteOfHour": 30,
                "DayOfWeek": 2,
                "DayOfMonth": 15,
            }),
            offending_code: Some(MAINTENANCE_START_TIME_INVALID),
            acceptable: json!({ "HourOfDay": 3, "MinuteOfHour": 30, "DayOfWeek": 2 }),
            missing_code: GATEWAY_NOT_FOUND,
            missing_message: GATEWAY_NOT_FOUND_MESSAGE,
            wrong_types: &["hypervisor", "vm", "appliance"],
        },
    ]
}

impl BodyRule {
    /// The request this operation makes of `arn` with `rest` as its remaining members.
    fn request(&self, arn: &str, rest: &Value) -> Value {
        let mut body = rest.clone();
        body[self.arn_member] = json!(arn);
        body
    }

    async fn send(&self, router: &MultiServiceRouter, arn: &str, rest: &Value) -> Reply {
        call(router, self.operation, &self.request(arn, rest)).await
    }

    /// The ARN of the resource this operation's member names, out of the fixture.
    fn live_arn(&self, fixture: &Fixture) -> String {
        match self.live {
            Live::Gateway => fixture.gateway.clone(),
            Live::Hypervisor => fixture.hypervisor.clone(),
        }
    }

    /// Every ARN beside the body that identifies no resource at this endpoint, with the case
    /// it is a row for: an in-region ARN of the kind the member names that nothing was
    /// stored under, every kind the member does NOT name, and another region's.
    fn arns_naming_nothing(&self) -> Vec<(String, String)> {
        let mut rows = vec![(
            format!("an in-region {} nothing was stored under", self.live_resource_type),
            match self.live {
                Live::Gateway => never_created_arn(),
                Live::Hypervisor => arn_in(REGION, "hypervisor", &absent_id("hypervisor")),
            },
        )];
        for resource_type in self.wrong_types {
            rows.push((
                format!("a {resource_type} ARN, a type this member does not name"),
                arn_of(resource_type, &absent_id(resource_type)),
            ));
        }
        rows.push((
            "an ARN of another region".to_string(),
            arn_in(ANOTHER_REGION, self.live_resource_type, &absent_id(self.live_resource_type)),
        ));
        rows
    }
}

/// One gateway, one hypervisor, and the association between them — so every operation below
/// has a resource that really exists to be compared against, and an acceptable body on it
/// is served rather than refused for something else.
struct Fixture {
    engine: std::sync::Arc<engine::InMemoryEngine>,
    router: MultiServiceRouter,
    gateway: String,
    hypervisor: String,
}

async fn fixture() -> Fixture {
    let engine = build_engine();
    let router = build_router(&engine);
    let gateway = create(&router, "gw-precedence").await;
    let hypervisor = import(&router, "hv-precedence", "198.51.100.140").await;
    let associated = associate(&router, &gateway, &hypervisor).await;
    assert_eq!(
        associated.status, 200,
        "the fixture's association must be accepted, got {} {:?}",
        associated.status, associated.body
    );
    Fixture {
        engine,
        router,
        gateway,
        hypervisor,
    }
}

/// Step 1: one offending body, one answer — whatever the ARN beside it names.
#[tokio::test]
async fn a_body_this_service_may_not_persist_is_refused_whatever_the_arn_names() {
    let fixture = fixture().await;
    let before = store_snapshot(&fixture.engine);

    for rule in body_rules() {
        let case = rule.operation;

        // The answer a resource that EXISTS gives is the one answer the condition has.
        let live = rule.live_arn(&fixture);
        let reference = rule.send(&fixture.router, &live, &rule.offending).await;
        let expected = answer_of(&reference);
        assert_eq!(
            (
                expected.status,
                expected.shape.as_deref(),
                expected.error_code.as_deref()
            ),
            (400, Some("ValidationException"), rule.offending_code),
            "case {case:?}: a body this service may not persist must be refused with 400 \
             ValidationException, got {expected:?}"
        );
        assert!(
            !expected.message.is_empty(),
            "case {case:?}: the refusal must state why the body was refused, got {expected:?}"
        );
        // The body refusal is NOT this service's answer for an ARN it can identify no
        // resource by, so the rows below really do distinguish the two.
        assert!(
            expected.error_code.as_deref() != Some(INVALID_RESOURCE_ARN)
                && expected.message != OUT_OF_REGION_MESSAGE
                && expected.message != UNEXPECTED_TYPE_MESSAGE,
            "case {case:?}: the body refusal must not be the identifier refusal, got \
             {expected:?}"
        );

        for (arn_case, arn) in rule.arns_naming_nothing() {
            let refused = rule.send(&fixture.router, &arn, &rule.offending).await;
            let actual = answer_of(&refused);
            assert_eq!(
                actual, expected,
                "case {case:?} on {arn_case:?}: the body must be answered exactly as it is \
                 for a resource that exists, got {actual:?}"
            );
        }
    }

    assert_eq!(
        store_snapshot(&fixture.engine),
        before,
        "a refused body must leave the store exactly as it was"
    );
}

/// Steps 2 and 3: a body this service may persist leaves the identifier gate to answer, and
/// only past that gate is the store asked whether the ARN names a record.
#[tokio::test]
async fn an_acceptable_body_takes_the_identifier_refusal_before_any_store_answer() {
    let fixture = fixture().await;
    let before = store_snapshot(&fixture.engine);

    for rule in body_rules() {
        let case = rule.operation;

        for (arn_case, arn) in rule.arns_naming_nothing() {
            let refused = rule.send(&fixture.router, &arn, &rule.acceptable).await;
            let actual = answer_of(&refused);
            // Which of the three answers is owed follows from the ARN alone: another
            // region's and a type the member does not name identify no resource of this
            // endpoint at all, and only an ARN that does is looked for in the store.
            let expected = if arn.contains(&format!(":{ANOTHER_REGION}:")) {
                Answer {
                    status: 400,
                    shape: Some("ValidationException".to_string()),
                    error_code: Some(INVALID_RESOURCE_ARN.to_string()),
                    message: OUT_OF_REGION_MESSAGE.to_string(),
                }
            } else if rule
                .wrong_types
                .iter()
                .any(|resource_type| arn.contains(&format!(":{resource_type}/")))
            {
                Answer {
                    status: 400,
                    shape: Some("ValidationException".to_string()),
                    error_code: Some(INVALID_RESOURCE_ARN.to_string()),
                    message: UNEXPECTED_TYPE_MESSAGE.to_string(),
                }
            } else {
                Answer {
                    status: 400,
                    shape: Some("ResourceNotFoundException".to_string()),
                    error_code: Some(rule.missing_code.to_string()),
                    message: rule.missing_message.to_string(),
                }
            };
            assert_eq!(
                actual, expected,
                "case {case:?} on {arn_case:?}: an acceptable body must take that ARN's own \
                 condition, got {actual:?}"
            );
        }
    }

    assert_eq!(
        store_snapshot(&fixture.engine),
        before,
        "a refused request must leave the store exactly as it was"
    );

    // The other side of both steps: every acceptable body IS served on the resource its
    // member names, so the refusals above are about the ARN and not about the body.
    for rule in body_rules() {
        let live = rule.live_arn(&fixture);
        let served = rule.send(&fixture.router, &live, &rule.acceptable).await;
        assert_eq!(
            served.status,
            200,
            "case {:?}: an acceptable body must be served on a resource that exists, got {} \
             {:?}",
            rule.operation,
            served.status,
            served.body
        );
    }
}

/// Where the line falls on the store's side: `PutHypervisorPropertyMappings` is the one
/// operation here whose precondition is a fact of the STORE beyond the record it resolves —
/// the appliance that would apply the mappings. So an acceptable body for a stored
/// hypervisor no gateway is associated with takes that precondition's refusal, while the
/// SAME request with an offending body is refused for the body, and with an ARN this
/// endpoint can identify no resource by for the identifier — neither of them for the
/// precondition.
#[tokio::test]
async fn the_stored_appliance_precondition_is_answered_last_of_the_three() {
    let fixture = fixture().await;
    // A hypervisor of this region that no gateway serves: the record resolves, so the only
    // thing left on the store's side is the appliance.
    let unserved = import(&fixture.router, "hv-unserved", "198.51.100.141").await;
    let before = store_snapshot(&fixture.engine);

    let rule = body_rules()
        .into_iter()
        .find(|rule| rule.operation == "PutHypervisorPropertyMappings")
        .expect("the table must carry the property-mappings operation");

    // The precondition itself, for the one ARN that reaches it.
    let refused = rule.send(&fixture.router, &unserved, &rule.acceptable).await;
    let answer = answer_of(&refused);
    assert_eq!(
        (
            answer.status,
            answer.shape.as_deref(),
            answer.error_code.as_deref()
        ),
        (400, Some("ValidationException"), Some(GATEWAY_OUT_OF_DATE)),
        "case a stored hypervisor no gateway serves: an acceptable body must take the \
         precondition's own refusal, got {answer:?}"
    );

    // The body rule comes first: the same record, an offending body.
    let for_the_body = rule.send(&fixture.router, &unserved, &rule.offending).await;
    let body_answer = answer_of(&for_the_body);
    assert_eq!(
        (
            body_answer.status,
            body_answer.shape.as_deref(),
            body_answer.error_code.as_deref()
        ),
        (400, Some("ValidationException"), None),
        "case a stored hypervisor no gateway serves: an offending body must be refused for \
         the body and not for the precondition, got {body_answer:?}"
    );
    assert_ne!(
        body_answer.message, answer.message,
        "case a stored hypervisor no gateway serves: the body refusal must not be the \
         precondition's sentence, got {body_answer:?}"
    );

    // And the identifier gate comes between them: an ARN of another region, and one of a
    // type this member does not name, are refused as the identifiers they are even though
    // the request would otherwise fail the precondition too.
    for (arn_case, arn, message) in [
        (
            "another region's hypervisor",
            arn_in(ANOTHER_REGION, "hypervisor", &absent_id("hypervisor")),
            OUT_OF_REGION_MESSAGE,
        ),
        (
            "a gateway ARN, a type this member does not name",
            arn_of("gateway", &absent_id("gateway")),
            UNEXPECTED_TYPE_MESSAGE,
        ),
    ] {
        let refused = rule.send(&fixture.router, &arn, &rule.acceptable).await;
        let actual = answer_of(&refused);
        assert_eq!(
            actual,
            Answer {
                status: 400,
                shape: Some("ValidationException".to_string()),
                error_code: Some(INVALID_RESOURCE_ARN.to_string()),
                message: message.to_string(),
            },
            "case {arn_case:?}: an ARN this endpoint can identify no resource by must be \
             refused as that identifier, got {actual:?}"
        );
    }

    assert_eq!(
        store_snapshot(&fixture.engine),
        before,
        "none of the refusals above may write anything"
    );
}
