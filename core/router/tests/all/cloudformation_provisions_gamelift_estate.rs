// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that declares one of the six Amazon GameLift Servers game-hosting
//! ESTATE types deploys: the alias, the custom location, the fleet, the game session queue, the
//! matchmaking rule set and the matchmaking configuration are created in that service's own
//! control plane, the stack publishes the identity and the ARN it answered, deleting the stack
//! takes the resource away — and a declaration the TYPE'S OWN SCHEMA refuses, or one whose name
//! that service already holds, rolls the stack back with CloudFormation's own account of why.
//!
//! The rule under test: **a resource type AWS publishes is one a template may declare, and a
//! declaration of it is deployed by calling the service that OWNS the type — so what the stack
//! publishes is what that service answered, what that service or the type's schema refuses is a
//! failed deployment rather than a template-format error, and a name the owning service already
//! holds fails CloudFormation's pre-create existence check.** Two crates have to agree for that
//! to hold (CloudFormation submits the template and makes the calls, Amazon GameLift Servers
//! serves them), so the suite lives here: a crate-local test can only ever see one side of it.
//!
//! The rows of the deploy table differ along what the rule generalises over: WHICH of the six
//! types the stack declares, how the resource is IDENTIFIED (the id that service mints for an
//! alias and a fleet, the name the declaration states for the other four), the declared
//! properties (a terminal routing strategy, a tagged location, an Anywhere fleet in a custom
//! location, a queue's timeout, a rule set's body, a configuration bound to that rule set),
//! whether one declaration DEPENDS on another in the same stack, which published return value
//! the output reads (`Ref`, `Fn::GetAtt` of each type's ARN), and the template spelling (JSON
//! with long-form intrinsics, YAML with the short-form tags).
//!
//! The refusal rows differ along WHO refuses: the type's own schema (an alias whose routing
//! strategy is in neither of the two forms the schema admits), CloudFormation's pre-create
//! existence check (a queue whose name is already held — by a client's own call, and by another
//! stack), and the owning service itself (an Anywhere fleet declaring no location). None of them
//! may ever see the `Template format error: Unrecognized resource types` refusal a type
//! CloudFormation does not know is answered with.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::{blocks_of, elements, form_encode, opt_element, outputs_of};

/// The region every request here is signed for, and so the region the stacks belong to.
const REGION: &str = "us-east-1";

/// How long a wait for a condition may run before the test gives up. Generous on purpose: what
/// is asserted is the condition, never the wall clock.
const DEADLINE: Duration = Duration::from_secs(60);

/// How long to leave between two looks at a condition that has not held yet.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

/// The fixed text CloudFormation refuses a template declaring a type it does NOT know with,
/// which is what the defect this suite pins answered for the six types AWS publishes.
const UNRECOGNIZED_TYPES: &str = "Unrecognized resource types";

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_gamelift_gamelift::EmulatedService::new(
        engine,
    ));
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what routes
/// the request. The signature is never checked: request authentication is off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation action over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation"))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Call one Amazon GameLift Servers operation over the awsJson1_1 wire its model declares.
async fn gamelift(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("gamelift.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("GameLift.{operation}"))
        .header("authorization", authorization("gamelift"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The `DescribeStacks` answer for a stack whose operation has settled in a terminal status.
async fn settled_stack(router: &MultiServiceRouter, case: &str, stack_name: &str) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack_name)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with body {body}"
        );
        let reported = opt_element(&body, "StackStatus").unwrap_or_default();
        if !reported.ends_with("_IN_PROGRESS") {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the stack never left {reported}, last body {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Submit one template and wait for the deployment to settle, answering the `DescribeStacks`
/// body. The create itself must be ACCEPTED: a published resource type is never refused as a
/// template-format error.
async fn create_and_settle(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    template: &str,
) -> String {
    let (status, body) = cloudformation(
        router,
        "CreateStack",
        &[("StackName", stack_name), ("TemplateBody", template)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack — every AWS::GameLift::* type AWS \
         publishes is one a template may declare — got {status} with body {body}"
    );
    assert!(
        !body.contains(UNRECOGNIZED_TYPES),
        "case {case:?}: expected every declared type to be recognised, got {body}"
    );
    settled_stack(router, case, stack_name).await
}

/// The validation RESULTS `DescribeEvents` reports for one stack: the logical id, the validation
/// that failed and what it reported, for every event carrying one.
async fn validation_results(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
) -> Vec<(String, String, String)> {
    let (status, body) = cloudformation(router, "DescribeEvents", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeEvents, got {status} with body {body}"
    );
    blocks_of(&body, "member")
        .iter()
        .filter(|event| opt_element(event, "ValidationName").is_some())
        .map(|event| {
            (
                opt_element(event, "LogicalResourceId").unwrap_or_default(),
                opt_element(event, "ValidationName").unwrap_or_default(),
                elements(event, "ValidationStatusReason")
                    .into_iter()
                    .next()
                    .unwrap_or_default(),
            )
        })
        .collect()
}

/// How ONE resource a row declares is read back out of Amazon GameLift Servers, and what the
/// stack must publish for it.
struct Declared {
    /// The output key carrying what `Ref` resolved to: the identity the resource is addressed
    /// by.
    id_output: &'static str,
    /// The output key carrying the ARN the type publishes, and the member that service's own
    /// record carries it in.
    arn_output: &'static str,
    arn_member: &'static str,
    /// The resource path that ARN carries before the identifier.
    arn_infix: &'static str,
    /// The prefix the published identity carries, for a resource whose id that service MINTS;
    /// the empty string for one the declaration names, whose identity is that name.
    id_prefix: &'static str,
    /// The read that finds the resource in that service.
    read: Readback,
    /// The members the record that service reports has to carry, each the value the template
    /// declared.
    reported: Value,
}

/// How one record is read back: a call that names the resource, or a listing it is found in.
enum Readback {
    /// `DescribeAlias { AliasId: <id> }` -> `Alias`.
    One {
        operation: &'static str,
        request_member: &'static str,
        record_member: &'static str,
    },
    /// `DescribeFleetAttributes { FleetIds: [<id>] }` -> `FleetAttributes`, matched on
    /// `match_member`; with no request member, the whole listing is asked for.
    InList {
        operation: &'static str,
        request_member: Option<&'static str>,
        record_member: &'static str,
        match_member: &'static str,
    },
}

/// One row: a template and the resources it declares.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    template: String,
    declared: Vec<Declared>,
}

/// The rule set body the matchmaking rows ship, which is the JSON document `RuleSetBody`
/// carries.
fn rule_set_body() -> String {
    json!({
        "name": "estate-demo",
        "ruleLanguageVersion": "1.0",
        "teams": [{"name": "alpha", "minPlayers": 1, "maxPlayers": 4}],
    })
    .to_string()
}

fn rows() -> Vec<Row> {
    vec![
        // An alias with a TERMINAL routing strategy, with both published return values read
        // back: the id that service minted and the ARN it built around it.
        Row {
            case: "an alias routed terminally, both return values read back",
            stack_name: "gamelift-alias-terminal",
            template: json!({
                "AWSTemplateFormatVersion": "2010-09-09",
                "Resources": {
                    "Alias": {
                        "Type": "AWS::GameLift::Alias",
                        "Properties": {
                            "Name": "retired-build",
                            "Description": "the old build",
                            "RoutingStrategy": {
                                "Type": "TERMINAL",
                                "Message": "This game version is no longer supported.",
                            },
                            "Tags": [{"Key": "team", "Value": "liveops"}],
                        }
                    }
                },
                "Outputs": {
                    "AliasRef": {"Value": {"Ref": "Alias"}},
                    "AliasArn": {"Value": {"Fn::GetAtt": ["Alias", "AliasArn"]}},
                }
            })
            .to_string(),
            declared: vec![Declared {
                id_output: "AliasRef",
                arn_output: "AliasArn",
                arn_member: "AliasArn",
                arn_infix: ":alias/",
                id_prefix: "alias-",
                read: Readback::One {
                    operation: "DescribeAlias",
                    request_member: "AliasId",
                    record_member: "Alias",
                },
                reported: json!({
                    "Name": "retired-build",
                    "Description": "the old build",
                    "RoutingStrategy": {
                        "Type": "TERMINAL",
                        "Message": "This game version is no longer supported.",
                    },
                }),
            }],
        },
        // A custom location with its own tags, in the YAML spelling with short-form
        // intrinsics: the location's NAME is its identity, and `LocationArn` is the one value
        // it publishes.
        Row {
            case: "a tagged custom location, YAML spelling",
            stack_name: "gamelift-custom-location",
            template: "\
Resources:
  Location:
    Type: AWS::GameLift::Location
    Properties:
      LocationName: custom-studio-west
      Tags:
        - Key: team
          Value: platform
Outputs:
  LocationRef:
    Value: !Ref Location
  LocationArn:
    Value: !GetAtt Location.LocationArn
"
            .to_string(),
            declared: vec![Declared {
                id_output: "LocationRef",
                arn_output: "LocationArn",
                arn_member: "LocationArn",
                arn_infix: ":location/",
                id_prefix: "",
                read: Readback::InList {
                    operation: "ListLocations",
                    request_member: None,
                    record_member: "Locations",
                    match_member: "LocationName",
                },
                reported: json!({"LocationName": "custom-studio-west"}),
            }],
        },
        // An Anywhere fleet in a custom location the SAME stack declares, with the fleet
        // depending on it: two declarations, two owning-service creates, and the fleet's own
        // minted id published.
        Row {
            case: "an Anywhere fleet in a custom location the same stack declares",
            stack_name: "gamelift-anywhere-fleet",
            template: json!({
                "Resources": {
                    "Location": {
                        "Type": "AWS::GameLift::Location",
                        "Properties": {"LocationName": "custom-anywhere-site"}
                    },
                    "Fleet": {
                        "Type": "AWS::GameLift::Fleet",
                        "DependsOn": "Location",
                        "Properties": {
                            "Name": "anywhere-fleet",
                            "Description": "player-owned compute",
                            "ComputeType": "ANYWHERE",
                            "Locations": [{"Location": "custom-anywhere-site"}],
                        }
                    }
                },
                "Outputs": {
                    "LocationRef": {"Value": {"Ref": "Location"}},
                    "LocationArn": {"Value": {"Fn::GetAtt": ["Location", "LocationArn"]}},
                    "FleetRef": {"Value": {"Ref": "Fleet"}},
                    "FleetArn": {"Value": {"Fn::GetAtt": ["Fleet", "FleetArn"]}},
                }
            })
            .to_string(),
            declared: vec![
                Declared {
                    id_output: "LocationRef",
                    arn_output: "LocationArn",
                    arn_member: "LocationArn",
                    arn_infix: ":location/",
                    id_prefix: "",
                    read: Readback::InList {
                        operation: "ListLocations",
                        request_member: None,
                        record_member: "Locations",
                        match_member: "LocationName",
                    },
                    reported: json!({"LocationName": "custom-anywhere-site"}),
                },
                Declared {
                    id_output: "FleetRef",
                    arn_output: "FleetArn",
                    arn_member: "FleetArn",
                    arn_infix: ":fleet/",
                    id_prefix: "fleet-",
                    read: Readback::InList {
                        operation: "DescribeFleetAttributes",
                        request_member: Some("FleetIds"),
                        record_member: "FleetAttributes",
                        match_member: "FleetId",
                    },
                    reported: json!({
                        "Name": "anywhere-fleet",
                        "Description": "player-owned compute",
                        "ComputeType": "ANYWHERE",
                    }),
                },
            ],
        },
        // A game session queue, identified by the name the declaration states, publishing the
        // one ARN its type returns.
        Row {
            case: "a game session queue with a declared timeout",
            stack_name: "gamelift-queue",
            template: json!({
                "Resources": {
                    "Queue": {
                        "Type": "AWS::GameLift::GameSessionQueue",
                        "Properties": {
                            "Name": "demo-queue",
                            "TimeoutInSeconds": 20,
                            "Tags": [{"Key": "team", "Value": "matchmaking"}],
                        }
                    }
                },
                "Outputs": {
                    "QueueRef": {"Value": {"Ref": "Queue"}},
                    "QueueArn": {"Value": {"Fn::GetAtt": ["Queue", "Arn"]}},
                }
            })
            .to_string(),
            declared: vec![Declared {
                id_output: "QueueRef",
                arn_output: "QueueArn",
                arn_member: "GameSessionQueueArn",
                arn_infix: ":gamesessionqueue/",
                id_prefix: "",
                read: Readback::InList {
                    operation: "DescribeGameSessionQueues",
                    request_member: Some("Names"),
                    record_member: "GameSessionQueues",
                    match_member: "Name",
                },
                reported: json!({"Name": "demo-queue", "TimeoutInSeconds": 20}),
            }],
        },
        // A matchmaking rule set and a configuration bound to it by `Ref`: the configuration
        // DEPENDS on the rule set, and the delete order is the reverse.
        Row {
            case: "a matchmaking rule set and a configuration bound to it",
            stack_name: "gamelift-matchmaking",
            template: json!({
                "Resources": {
                    "RuleSet": {
                        "Type": "AWS::GameLift::MatchmakingRuleSet",
                        "Properties": {"Name": "demo-rs", "RuleSetBody": rule_set_body()}
                    },
                    "Config": {
                        "Type": "AWS::GameLift::MatchmakingConfiguration",
                        "DependsOn": "RuleSet",
                        "Properties": {
                            "Name": "demo-cfg",
                            "AcceptanceRequired": false,
                            "RequestTimeoutSeconds": 15,
                            "RuleSetName": {"Ref": "RuleSet"},
                            "FlexMatchMode": "STANDALONE",
                        }
                    }
                },
                "Outputs": {
                    "RuleSetRef": {"Value": {"Ref": "RuleSet"}},
                    "RuleSetArn": {"Value": {"Fn::GetAtt": ["RuleSet", "Arn"]}},
                    "ConfigRef": {"Value": {"Ref": "Config"}},
                    "ConfigArn": {"Value": {"Fn::GetAtt": ["Config", "Arn"]}},
                }
            })
            .to_string(),
            declared: vec![
                Declared {
                    id_output: "RuleSetRef",
                    arn_output: "RuleSetArn",
                    arn_member: "RuleSetArn",
                    arn_infix: ":matchmakingruleset/",
                    id_prefix: "",
                    read: Readback::InList {
                        operation: "DescribeMatchmakingRuleSets",
                        request_member: None,
                        record_member: "RuleSets",
                        match_member: "RuleSetName",
                    },
                    reported: json!({"RuleSetBody": rule_set_body()}),
                },
                Declared {
                    id_output: "ConfigRef",
                    arn_output: "ConfigArn",
                    arn_member: "ConfigurationArn",
                    arn_infix: ":matchmakingconfiguration/",
                    id_prefix: "",
                    read: Readback::InList {
                        operation: "DescribeMatchmakingConfigurations",
                        request_member: None,
                        record_member: "Configurations",
                        match_member: "Name",
                    },
                    reported: json!({
                        "Name": "demo-cfg",
                        "AcceptanceRequired": false,
                        "RequestTimeoutSeconds": 15,
                        "RuleSetName": "demo-rs",
                        "FlexMatchMode": "STANDALONE",
                    }),
                },
            ],
        },
    ]
}

/// The record Amazon GameLift Servers reports for one resource, by the identity the stack
/// published, or `None` where that service holds none.
async fn described(
    router: &MultiServiceRouter,
    declared: &Declared,
    identity: &str,
) -> Option<Value> {
    match &declared.read {
        Readback::One {
            operation,
            request_member,
            record_member,
        } => {
            let (status, body) =
                gamelift(router, operation, &json!({ *request_member: identity })).await;
            if status != 200 {
                return None;
            }
            body.get(*record_member).cloned()
        }
        Readback::InList {
            operation,
            request_member,
            record_member,
            match_member,
        } => {
            let request = match request_member {
                Some(member) => json!({ *member: [identity] }),
                None => json!({}),
            };
            let (status, body) = gamelift(router, operation, &request).await;
            if status != 200 {
                return None;
            }
            body.get(*record_member)
                .and_then(Value::as_array)
                .and_then(|records| {
                    records
                        .iter()
                        .find(|record| {
                            record.get(*match_member).and_then(Value::as_str) == Some(identity)
                        })
                        .cloned()
                })
        }
    }
}

/// The deploy table: every row's stack reaches `CREATE_COMPLETE`, publishes what the owning
/// service answered, is readable through that service's own reads, and is gone from it once the
/// stack is deleted.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn a_gamelift_estate_declaration_is_deployed_in_the_owning_service() {
    let router = build_router();
    for row in rows() {
        let case = row.case;
        let body = create_and_settle(&router, case, row.stack_name, &row.template).await;
        assert_eq!(
            opt_element(&body, "StackStatus").as_deref(),
            Some("CREATE_COMPLETE"),
            "case {case:?}: expected the stack to reach CREATE_COMPLETE, got {body}"
        );
        let outputs: BTreeMap<String, String> = outputs_of(&body);

        let mut published: Vec<(String, &Declared)> = Vec::new();
        for declared in &row.declared {
            let identity = outputs
                .get(declared.id_output)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: no {} output in {body}", declared.id_output)
                })
                .clone();
            assert!(
                identity.starts_with(declared.id_prefix),
                "case {case:?}: expected the published identity to start with {:?}, got \
                 {identity:?}",
                declared.id_prefix
            );

            // The resource is in the service that OWNS it, under the identity the stack
            // published: that is what makes the deployment real rather than bookkeeping.
            let record = described(&router, declared, &identity)
                .await
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: Amazon GameLift Servers holds no record for the \
                         published identity {identity:?}"
                    )
                });
            for (member, expected) in declared
                .reported
                .as_object()
                .expect("each row states the members it expects")
            {
                assert_eq!(
                    record.get(member),
                    Some(expected),
                    "case {case:?}: expected the record to report {member} as {expected}, got \
                     {record}"
                );
            }

            // The ARN the stack publishes is the one that service reports for the resource,
            // read off its own record rather than recomputed by CloudFormation.
            let reported_arn = record
                .get(declared.arn_member)
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("case {case:?}: no {} in {record}", declared.arn_member))
                .to_string();
            assert!(
                reported_arn.contains(declared.arn_infix) && reported_arn.ends_with(&identity),
                "case {case:?}: expected the reported ARN to carry {} and the published \
                 identity, got {reported_arn:?}",
                declared.arn_infix
            );
            let published_arn = outputs.get(declared.arn_output).unwrap_or_else(|| {
                panic!("case {case:?}: no {} output in {body}", declared.arn_output)
            });
            assert_eq!(
                published_arn, &reported_arn,
                "case {case:?}: expected the published ARN to be the one Amazon GameLift \
                 Servers reports, got {published_arn:?}"
            );
            published.push((identity, declared));
        }

        // Deleting the stack takes every resource away in the service that held them: its own
        // read of each identity then finds nothing.
        let (status, deleted) =
            cloudformation(&router, "DeleteStack", &[("StackName", row.stack_name)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {deleted}"
        );
        for (identity, declared) in &published {
            let deadline = Instant::now() + DEADLINE;
            let mut gone = false;
            loop {
                if described(&router, declared, identity).await.is_none() {
                    gone = true;
                    break;
                }
                if Instant::now() >= deadline {
                    break;
                }
                tokio::time::sleep(POLL_INTERVAL).await;
            }
            assert!(
                gone,
                "case {case:?}: expected {identity} to be gone from Amazon GameLift Servers \
                 after the stack was deleted"
            );
        }
    }
}

/// A fleet a stack deployed reports its REMOTE LOCATIONS through that service's own
/// `DescribeFleetLocationAttributes`, which is how a client reads back the locations a template
/// asked for.
///
/// The rows differ along what the read generalises over: the whole set asked for with no
/// `Locations` at all, one location named, several named in an order of the caller's own, and
/// the fleet's own HOME Region (which is not a remote location of it). A location the fleet
/// does not have, and a fleet that service does not hold, are both refusals rather than rows.
#[tokio::test]
async fn a_deployed_fleet_reports_the_locations_it_was_declared_with() {
    let router = build_router();
    const STACK: &str = "gamelift-fleet-locations";
    let case = "a fleet declared in two custom locations";
    let template = json!({
        "Resources": {
            "First": {
                "Type": "AWS::GameLift::Location",
                "Properties": {"LocationName": "custom-site-one"}
            },
            "Second": {
                "Type": "AWS::GameLift::Location",
                "Properties": {"LocationName": "custom-site-two"}
            },
            "Fleet": {
                "Type": "AWS::GameLift::Fleet",
                "DependsOn": ["First", "Second"],
                "Properties": {
                    "Name": "multi-location-fleet",
                    "ComputeType": "ANYWHERE",
                    "Locations": [
                        {"Location": "custom-site-one"},
                        {"Location": "custom-site-two"},
                    ],
                }
            }
        },
        "Outputs": {"FleetRef": {"Value": {"Ref": "Fleet"}}}
    })
    .to_string();
    let body = create_and_settle(&router, case, STACK, &template).await;
    assert_eq!(
        opt_element(&body, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case {case:?}: expected the stack to reach CREATE_COMPLETE, got {body}"
    );
    let fleet_id = outputs_of(&body)
        .get("FleetRef")
        .expect("the stack publishes the fleet's id")
        .clone();

    // The locations one read reports, as the `(Location, Status)` pairs a client reads off it.
    let locations = |answered: &Value| -> Vec<(String, String)> {
        answered
            .get("LocationAttributes")
            .and_then(Value::as_array)
            .map(|attributes| {
                attributes
                    .iter()
                    .map(|entry| {
                        let state = entry.get("LocationState").cloned().unwrap_or(Value::Null);
                        (
                            state
                                .get("Location")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                            state
                                .get("Status")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string(),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    };

    // An Anywhere fleet is ACTIVE on creation. Its home Region is NOT among what this read
    // reports: the operation's own doc is "retrieves information on a fleet's REMOTE
    // locations", where `CreateFleetOutput$LocationStates` is documented the other way.
    let active = |location: &str| (location.to_string(), "ACTIVE".to_string());
    /// One row: the case, the request it puts, and the `(Location, Status)` pairs it must
    /// report.
    type LocationRow = (&'static str, Value, Vec<(String, String)>);
    let rows: Vec<LocationRow> = vec![
        (
            "every remote location, with none named",
            json!({"FleetId": &fleet_id}),
            vec![active("custom-site-one"), active("custom-site-two")],
        ),
        (
            "one location named",
            json!({"FleetId": &fleet_id, "Locations": ["custom-site-two"]}),
            vec![active("custom-site-two")],
        ),
        (
            "several named, in the order they are requested",
            json!({
                "FleetId": &fleet_id,
                "Locations": ["custom-site-two", "custom-site-one"],
            }),
            vec![active("custom-site-two"), active("custom-site-one")],
        ),
        (
            "the fleet's own home Region, which is no remote location of it",
            json!({"FleetId": &fleet_id, "Locations": [REGION]}),
            Vec::new(),
        ),
    ];
    for (row, request, expected) in rows {
        let (status, answered) =
            gamelift(&router, "DescribeFleetLocationAttributes", &request).await;
        assert_eq!(
            status, 200,
            "case {row:?}: expected HTTP 200, got {status} with {answered}"
        );
        let reported = locations(&answered);
        assert_eq!(
            reported, expected,
            "case {row:?}: expected {expected:?}, got {reported:?}"
        );
        assert_eq!(
            answered.get("FleetId").and_then(Value::as_str),
            Some(fleet_id.as_str()),
            "case {row:?}: expected the answer to name the fleet it is about, got {answered}"
        );
    }

    // A location the fleet does not deploy to is a resource that is not there, so the filter
    // that names it is refused rather than narrowed to nothing: the caller can tell "this is
    // not a location of the fleet" from "this location reported nothing".
    let (status, refused) = gamelift(
        &router,
        "DescribeFleetLocationAttributes",
        &json!({"FleetId": &fleet_id, "Locations": ["custom-site-three"]}),
    )
    .await;
    let code = refused
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let message = refused
        .get("Message")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        status == 400
            && code.ends_with("NotFoundException")
            && message == format!("Fleet {fleet_id} is not present in location custom-site-three"),
        "case \"a location the fleet does not have\": expected the modelled NotFoundException \
         naming that location, got {status} with {refused}"
    );

    // A fleet that service does not hold is its modelled `NotFoundException`, not an empty
    // page: the caller named a resource that is not there.
    let (status, refused) = gamelift(
        &router,
        "DescribeFleetLocationAttributes",
        &json!({"FleetId": "fleet-00000000-0000-4000-8000-000000000000"}),
    )
    .await;
    let code = refused
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        status == 400 && code.ends_with("NotFoundException"),
        "case \"a fleet nothing created\": expected the modelled NotFoundException, got \
         {status} with {refused}"
    );
}

/// An alias whose `RoutingStrategy` is in NEITHER of the two forms the type's schema admits is
/// refused by the PROVIDER'S model validation: nothing is asked of the owning service, the
/// stack rolls back, and the resource records the schema validator's own account of the choice
/// nothing matched.
#[tokio::test]
async fn a_routing_strategy_in_neither_form_fails_the_alias_resource() {
    let router = build_router();
    // The rows differ along which form the declaration is MISSING a member of: a simple
    // strategy with no fleet to resolve to, and a terminal one with no message to display.
    let rows: &[(&str, &str, Value)] = &[
        (
            "a simple routing strategy naming no fleet",
            "gamelift-alias-simple-no-fleet",
            json!({"Type": "SIMPLE"}),
        ),
        (
            "a terminal routing strategy carrying no message",
            "gamelift-alias-terminal-no-message",
            json!({"Type": "TERMINAL"}),
        ),
    ];
    // The fixed text of the sentence the schema validator reports a `oneOf` nothing matched
    // with, whose variable parts are the property's pointer and the number of subschemas.
    let expected_reason = "Model validation failed (#/RoutingStrategy: #: only 1 subschema \
                           matches out of 2)\n#/RoutingStrategy: #: no subschema matched out \
                           of the total 2 subschemas (#/RoutingStrategy)";
    for (case, stack_name, routing_strategy) in rows {
        let template = json!({
            "Resources": {
                "Alias": {
                    "Type": "AWS::GameLift::Alias",
                    "Properties": {"Name": "half-declared", "RoutingStrategy": routing_strategy}
                }
            },
            "Outputs": {"AliasRef": {"Value": {"Ref": "Alias"}}}
        })
        .to_string();
        let body = create_and_settle(&router, case, stack_name, &template).await;
        assert_eq!(
            opt_element(&body, "StackStatus").as_deref(),
            Some("ROLLBACK_COMPLETE"),
            "case {case:?}: expected the failed create to roll back rather than publish an id \
             Amazon GameLift Servers never minted, got {body}"
        );
        assert!(
            outputs_of(&body).is_empty(),
            "case {case:?}: expected no output for a resource nothing created, got {body}"
        );

        let (_, events) =
            cloudformation(&router, "DescribeStackEvents", &[("StackName", stack_name)]).await;
        assert!(
            !events.contains(UNRECOGNIZED_TYPES),
            "case {case:?}: expected no template-format error for a type AWS publishes, got \
             {events}"
        );
        let reasons = elements(&events, "ResourceStatusReason");
        assert!(
            reasons.iter().any(|reason| reason.contains(expected_reason)
                && reason.contains("HandlerErrorCode: InvalidRequest")),
            "case {case:?}: expected a failure reason quoting the schema validator's account \
             of the choice nothing matched, got {reasons:?}"
        );

        // And nothing reached Amazon GameLift Servers: no alias of any kind was created.
        let (status, listed) = gamelift(&router, "ListAliases", &json!({})).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected ListAliases to answer 200, got {status} with {listed}"
        );
        let aliases = listed
            .get("Aliases")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or_default();
        assert_eq!(
            aliases, 0,
            "case {case:?}: expected the provider to refuse before calling the owning \
             service, got {listed}"
        );
    }
}

/// A game session queue whose NAME Amazon GameLift Servers already holds fails
/// CloudFormation's PRE-CREATE existence check: the stack rolls back with a
/// `NAME_CONFLICT_VALIDATION` result naming the type and the identifier, and the queue that was
/// already there is untouched.
///
/// The rows differ along WHO holds the name — a client's own call to that service, and another
/// live stack of the Region — because that service refuses a queue name in use as a plain
/// invalid request, so nothing of CloudFormation's could name a holding stack either way.
#[tokio::test]
async fn a_queue_name_already_held_fails_before_provisioning() {
    let queue_template = |name: &str, timeout: u32| {
        json!({
            "Resources": {
                "Queue": {
                    "Type": "AWS::GameLift::GameSessionQueue",
                    "Properties": {"Name": name, "TimeoutInSeconds": timeout}
                }
            }
        })
        .to_string()
    };
    /// Who already holds the name a row's template asks for.
    enum Holder {
        /// A client's own `CreateGameSessionQueue`, outside any stack.
        AClient,
        /// Another live stack of the Region, which deployed the queue itself.
        AnotherStack,
    }
    let rows: &[(&str, &str, &str, Holder)] = &[
        (
            "a queue name a client's own CreateGameSessionQueue already holds",
            "client-held-queue",
            "gamelift-queue-client-conflict",
            Holder::AClient,
        ),
        (
            "a queue name another live stack of the Region already holds",
            "stack-held-queue",
            "gamelift-queue-stack-conflict",
            Holder::AnotherStack,
        ),
    ];
    for (case, held, stack, holder) in rows {
        let router = build_router();
        match holder {
            Holder::AClient => {
                let (status, created) = gamelift(
                    &router,
                    "CreateGameSessionQueue",
                    &json!({"Name": held, "TimeoutInSeconds": 45}),
                )
                .await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: seeding the queue must succeed, got {status} with {created}"
                );
            }
            Holder::AnotherStack => {
                let body = create_and_settle(
                    &router,
                    case,
                    "gamelift-queue-owner",
                    &queue_template(held, 45),
                )
                .await;
                assert_eq!(
                    opt_element(&body, "StackStatus").as_deref(),
                    Some("CREATE_COMPLETE"),
                    "case {case:?}: the owning stack must deploy, got {body}"
                );
            }
        }

        let body = create_and_settle(&router, case, stack, &queue_template(held, 20)).await;
        assert_eq!(
            opt_element(&body, "StackStatus").as_deref(),
            Some("ROLLBACK_COMPLETE"),
            "case {case:?}: expected the create to be refused before anything was \
             provisioned, got {body}"
        );

        let results = validation_results(&router, case, stack).await;
        let expected = vec![(
            "Queue".to_string(),
            "NAME_CONFLICT_VALIDATION".to_string(),
            format!(
                "Resource of type 'AWS::GameLift::GameSessionQueue' with identifier '{held}' \
                 already exists."
            ),
        )];
        assert_eq!(
            results, expected,
            "case {case:?}: expected exactly the name-conflict validation result, got \
             {results:?}"
        );

        // The queue that was already there kept the settings whoever made it gave it: the
        // refused deployment touched nothing.
        let (status, queues) = gamelift(
            &router,
            "DescribeGameSessionQueues",
            &json!({"Names": [held]}),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DescribeGameSessionQueues to answer 200, got {status} \
             with {queues}"
        );
        let timeout = queues
            .get("GameSessionQueues")
            .and_then(Value::as_array)
            .and_then(|queues| queues.first())
            .and_then(|queue| queue.get("TimeoutInSeconds"))
            .and_then(Value::as_i64);
        assert_eq!(
            timeout,
            Some(45),
            "case {case:?}: expected the queue that was already there to be untouched, got \
             {queues}"
        );
    }
}

/// An Anywhere fleet declaring NO location is the OWNING service's own refusal, reported on the
/// resource that failed: the stack rolls back carrying that service's sentence rather than a
/// template-format error.
#[tokio::test]
async fn a_declaration_the_owning_service_refuses_fails_the_resource() {
    let router = build_router();
    const STACK: &str = "gamelift-fleet-no-location";
    let case = "an Anywhere fleet declaring no location at all";
    let template = json!({
        "Resources": {
            "Fleet": {
                "Type": "AWS::GameLift::Fleet",
                "Properties": {"Name": "location-less", "ComputeType": "ANYWHERE"}
            }
        }
    })
    .to_string();
    let body = create_and_settle(&router, case, STACK, &template).await;
    assert_eq!(
        opt_element(&body, "StackStatus").as_deref(),
        Some("ROLLBACK_COMPLETE"),
        "case {case:?}: expected the failed create to roll back, got {body}"
    );

    let (_, events) = cloudformation(&router, "DescribeStackEvents", &[("StackName", STACK)]).await;
    assert!(
        !events.contains(UNRECOGNIZED_TYPES),
        "case {case:?}: expected no template-format error for a type AWS publishes, got {events}"
    );
    let reasons = elements(&events, "ResourceStatusReason");
    assert!(
        reasons.iter().any(|reason| reason
            .contains("Location configuration(s) cannot be empty.")
            && reason.contains("(Service: GameLift, Status Code: 400, Request ID:")),
        "case {case:?}: expected the owning service's own refusal on the failed resource, got \
         {reasons:?}"
    );
    assert!(
        !reasons.iter().any(|reason| reason.contains("NotImplemented")),
        "case {case:?}: expected the owning service's own refusal rather than an unimplemented \
         one, got {reasons:?}"
    );
}
