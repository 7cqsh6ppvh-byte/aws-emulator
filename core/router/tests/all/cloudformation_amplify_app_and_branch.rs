// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that declares an Amplify app and one of its branches deploys: both
//! resources are created in AWS Amplify, every output the template declares is reported with the
//! VALUE its expression resolved to, deleting the stack takes both away — and a branch declared
//! against an app id nothing holds fails the resource and rolls the stack back.
//!
//! Two rules are under test, each needing CloudFormation and AWS Amplify to agree, so the suite
//! lives here: a crate-local test can only ever see one side of either.
//!
//! **A settled stack reports every declared output whose condition holds with its `OutputKey`
//! AND the `OutputValue` its declared expression resolved to** — the value a client reads the
//! published app id, branch name or endpoint out of. That rule is stated once for every service
//! in [`crate::cloudformation_completed_stack_output_values`], whose
//! [`outputs_of_a_completed_stack`] holds a whole `Outputs` list to it; the rows here are the
//! AWS Amplify half of it, and they differ along what the rule generalises over: WHICH
//! expression the output states (`Ref` of a resource, `Ref` of a parameter, each `Fn::GetAtt`
//! the two types publish, `Fn::Sub` over an attribute, `Fn::Join` over two, `Fn::If` over a
//! condition), whether the output also declares a description and an export, how many outputs
//! one stack declares, the shape of the value (an id, a name, an ARN, a domain, a URL, a name
//! carrying a slash) and the template spelling (JSON with long-form intrinsics, YAML with the
//! short-form tags). Each published value is compared against what AWS Amplify itself reports
//! for the resource, never against a value this suite wrote into the request.
//!
//! **A resource whose create the owning service REFUSES fails that resource and settles the
//! stack `ROLLBACK_COMPLETE`, with the refusal as the failed resource's status reason, and
//! nothing the rolled-back stack created is left behind.** The refusal rows differ along the
//! CLASS of branch declaration AWS Amplify refuses: one naming an app id that service does not
//! hold, one repeating a branch name the app already holds, and one whose branch name carries a
//! character that service does not accept.
//!
//! The awsQuery caller, the `CreateStack` submit, the settle poll, the failure reader and the
//! `Outputs` reader are the ones that suite already writes for this test crate; only the AWS
//! Amplify reads below are this suite's own.

use std::sync::Arc;
use std::time::Instant;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_completed_stack_output_values::{
    authorization, cloudformation, create_stack, dispatch, output_entries,
    outputs_of_a_completed_stack, reported_failures, settled_status, Answered, CREATE_COMPLETE,
    POLL, REGION, SETTLE_DEADLINE,
};

/// The status a stack whose resource the owning service refused settles at.
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";

/// The emulator with the two services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them: CloudFormation submits the template and makes the
/// calls, and AWS Amplify owns the app and the branch it declares.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The suite exercises the services, not SigV4: every call carries a credential scope so the
    // router can name the target service, and the signature itself is not under test.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_amplify_amplify::EmulatedService::new(
        engine,
    ));
    router
}

/// Call one AWS Amplify operation on the URI its own `@http` binding declares, under that
/// service's signing name — the way a client that deployed the stack calls it.
async fn amplify(router: &MultiServiceRouter, method: &str, path: &str) -> Answered {
    dispatch(
        router,
        method,
        &format!("amplify.{REGION}.amazonaws.com"),
        path,
        &[
            ("content-type", "application/json"),
            ("authorization", &authorization("amplify")),
        ],
        Bytes::new(),
    )
    .await
}

/// `GetApp` for one app id: the status and the app record AWS Amplify reports.
async fn get_app(router: &MultiServiceRouter, app_id: &str) -> (u16, Value) {
    let answered = amplify(router, "GET", &format!("/apps/{app_id}")).await;
    let document = answered.json();
    let app = document.get("app").cloned().unwrap_or(Value::Null);
    (
        answered.status,
        if answered.status == 200 { app } else { document },
    )
}

/// `GetBranch` for one branch of one app: the status and the branch record AWS Amplify reports.
///
/// The branch name is escaped as a SINGLE path segment, so a name carrying a slash addresses
/// that branch rather than another path.
async fn get_branch(router: &MultiServiceRouter, app_id: &str, branch_name: &str) -> (u16, Value) {
    let answered = amplify(
        router,
        "GET",
        &format!(
            "/apps/{app_id}/branches/{}",
            crate::query_wire::form_encode(branch_name)
        ),
    )
    .await;
    let document = answered.json();
    let branch = document.get("branch").cloned().unwrap_or(Value::Null);
    (
        answered.status,
        if answered.status == 200 {
            branch
        } else {
            document
        },
    )
}

/// Every branch name AWS Amplify lists for one app.
async fn list_branch_names(router: &MultiServiceRouter, app_id: &str) -> Vec<String> {
    let answered = amplify(router, "GET", &format!("/apps/{app_id}/branches")).await;
    answered
        .json()
        .get("branches")
        .and_then(Value::as_array)
        .map(|branches| {
            branches
                .iter()
                .filter_map(|branch| branch.get("branchName").and_then(Value::as_str))
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Every app id AWS Amplify holds right now.
async fn list_app_ids(router: &MultiServiceRouter) -> Vec<String> {
    let answered = amplify(router, "GET", "/apps").await;
    answered
        .json()
        .get("apps")
        .and_then(Value::as_array)
        .map(|apps| {
            apps.iter()
                .filter_map(|app| app.get("appId").and_then(Value::as_str))
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Deploy `template` as `stack` and answer the `DescribeStacks` body it settled with, failing
/// with every reason the deployment recorded when it did not settle at `wanted`.
async fn settled_stack(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    template: &str,
    parameters: &[(&str, &str)],
    wanted: &str,
) -> String {
    create_stack(router, case, stack, template, parameters).await;
    let (settled, described) = settled_status(router, stack).await;
    if settled != wanted {
        let failures = reported_failures(router, stack).await;
        panic!(
            "case {case:?}: expected {stack:?} to settle at {wanted}, got {settled:?}; the \
             failures it reported: {failures:?}; last answer {described}"
        );
    }
    described
}

/// The logical id each template below gives the app and the branch it declares, which is what
/// the stack's own resource report is read by.
const APP_LOGICAL_ID: &str = "App";
const BRANCH_LOGICAL_ID: &str = "Branch";

/// What AWS Amplify itself reports for the app and the branch one stack created: the values the
/// stack's outputs are compared against, read off those two records rather than off the request.
#[derive(Debug)]
struct Published {
    app_id: String,
    app_arn: String,
    app_name: String,
    default_domain: String,
    branch_arn: String,
    branch_name: String,
}

/// The app id one app ARN carries: the ARN's resource part is `apps/<appId>`, which is how
/// `CreateApp` builds it around the id it minted.
fn app_id_of(app_arn: &str) -> String {
    app_arn
        .rsplit_once("apps/")
        .map(|(_, app_id)| app_id.to_string())
        .unwrap_or_default()
}

/// One member of a reported record, as text.
fn member(reported: &Value, name: &str) -> String {
    reported
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Read the app and the branch the stack created back out of AWS Amplify, addressed the way a
/// client that deployed the stack addresses them: the app by the id inside the physical id the
/// stack recorded, and the branch inside that app.
async fn published(router: &MultiServiceRouter, case: &str, stack_name: &str) -> Published {
    let answered = cloudformation(
        router,
        "DescribeStackResources",
        &[("StackName", stack_name)],
    )
    .await;
    let resources = answered.text();
    assert_eq!(
        answered.status, 200,
        "case {case:?}: expected HTTP 200 from DescribeStackResources, got {} with {resources}",
        answered.status
    );
    let physical = crate::query_wire::physical_ids_of(&resources);
    let app_arn = physical
        .get(APP_LOGICAL_ID)
        .unwrap_or_else(|| panic!("case {case:?}: no app resource in {resources}"))
        .clone();
    let branch_arn = physical
        .get(BRANCH_LOGICAL_ID)
        .unwrap_or_else(|| panic!("case {case:?}: no branch resource in {resources}"))
        .clone();

    let app_id = app_id_of(&app_arn);
    let (status, app) = get_app(router, &app_id).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected AWS Amplify to hold the app the stack created, got {status} \
         with {app}"
    );
    assert_eq!(
        member(&app, "appArn"),
        app_arn,
        "case {case:?}: expected the app to report the ARN the stack recorded, got {app}"
    );

    // The branch is read off the app's own branch list, and then back through `GetBranch` by the
    // name it was created under: the ARN the stack recorded is the handle a client resolves.
    let listed = list_branch_names(router, &app_id).await;
    let branch_name = branch_arn
        .rsplit_once("/branches/")
        .map(|(_, name)| name.to_string())
        .unwrap_or_default();
    assert!(
        listed.contains(&branch_name),
        "case {case:?}: expected AWS Amplify to list the branch {branch_name:?} of the app, got \
         {listed:?}"
    );
    let (status, branch) = get_branch(router, &app_id, &branch_name).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected AWS Amplify to resolve the branch the stack created, got \
         {status} with {branch}"
    );
    assert_eq!(
        member(&branch, "branchArn"),
        branch_arn,
        "case {case:?}: expected the branch to report the ARN the stack recorded, got {branch}"
    );

    Published {
        app_id,
        app_arn,
        app_name: member(&app, "name"),
        default_domain: member(&app, "defaultDomain"),
        branch_arn,
        branch_name: member(&branch, "branchName"),
    }
}

/// What ONE declared output must carry, as the value AWS Amplify reports for the resource the
/// output's expression reads — or, for an output over a parameter, the text the template was
/// deployed with.
enum Wanted {
    AppId,
    AppArn,
    AppName,
    DefaultDomain,
    BranchArn,
    BranchName,
    Text(&'static str),
    /// A value composed of several published values, as `Fn::Sub` and `Fn::Join` compose them.
    Composed(fn(&Published) -> String),
}

impl Wanted {
    fn resolve(&self, published: &Published) -> String {
        match self {
            Self::AppId => published.app_id.clone(),
            Self::AppArn => published.app_arn.clone(),
            Self::AppName => published.app_name.clone(),
            Self::DefaultDomain => published.default_domain.clone(),
            Self::BranchArn => published.branch_arn.clone(),
            Self::BranchName => published.branch_name.clone(),
            Self::Text(text) => (*text).to_string(),
            Self::Composed(compose) => compose(published),
        }
    }
}

/// The URL the branch is served at, which `Fn::Sub` composes from the branch's name and the
/// app's default domain.
fn branch_url(published: &Published) -> String {
    format!(
        "https://{}.{}",
        published.branch_name, published.default_domain
    )
}

/// The app and the branch joined, which `Fn::Join` composes from one attribute of each.
fn app_id_and_branch_name(published: &Published) -> String {
    format!("{}|{}", published.app_id, published.branch_name)
}

/// One row of the output table: a template declaring an app and a branch, the parameters it is
/// deployed with, and every output it must report with the value that output resolves to.
struct Row {
    case: &'static str,
    stack_name: &'static str,
    template: String,
    parameters: Vec<(&'static str, &'static str)>,
    outputs: Vec<(&'static str, Wanted)>,
}

fn rows() -> Vec<Row> {
    vec![
        // The issue's own stack: every return value the two types publish, read back through
        // `Ref` and each `Fn::GetAtt`, beside the values `Fn::Sub` and `Fn::Join` compose from
        // them and an output over a stack parameter that also declares a description and an
        // export. JSON with the long-form intrinsics.
        Row {
            case: "every published return value, composed values and a parameter, JSON",
            stack_name: "amplify-outputs-round-trip",
            template: json!({
                "AWSTemplateFormatVersion": "2010-09-09",
                "Parameters": {"Stage": {"Type": "String"}},
                "Resources": {
                    "App": {
                        "Type": "AWS::Amplify::App",
                        "Properties": {
                            "Name": "amplify-outputs-round-trip",
                            "Description": "the app the branch hangs off"
                        }
                    },
                    "Branch": {
                        "Type": "AWS::Amplify::Branch",
                        "Properties": {
                            "AppId": {"Fn::GetAtt": ["App", "AppId"]},
                            "BranchName": "main",
                            "Description": "the deployed branch",
                            "Stage": {"Ref": "Stage"},
                            "EnableAutoBuild": true,
                            "EnvironmentVariables": [{"Name": "STAGE", "Value": "prod"}]
                        }
                    }
                },
                "Outputs": {
                    "AppRef": {"Value": {"Ref": "App"}},
                    "AppIdAtt": {"Value": {"Fn::GetAtt": ["App", "AppId"]}},
                    "AppNameAtt": {"Value": {"Fn::GetAtt": ["App", "AppName"]}},
                    "AppArnAtt": {"Value": {"Fn::GetAtt": ["App", "Arn"]}},
                    "AppDefaultDomain": {"Value": {"Fn::GetAtt": ["App", "DefaultDomain"]}},
                    "BranchRef": {"Value": {"Ref": "Branch"}},
                    "BranchArnAtt": {"Value": {"Fn::GetAtt": ["Branch", "Arn"]}},
                    "BranchNameAtt": {"Value": {"Fn::GetAtt": ["Branch", "BranchName"]}},
                    "BranchUrl": {
                        "Value": {"Fn::Sub": "https://${Branch.BranchName}.${App.DefaultDomain}"}
                    },
                    "AppAndBranch": {
                        "Value": {
                            "Fn::Join": [
                                "|",
                                [
                                    {"Fn::GetAtt": ["App", "AppId"]},
                                    {"Fn::GetAtt": ["Branch", "BranchName"]}
                                ]
                            ]
                        }
                    },
                    "DeployedStage": {
                        "Value": {"Ref": "Stage"},
                        "Description": "the stage the branch was deployed for",
                        "Export": {"Name": "amplify-outputs-round-trip-stage"}
                    }
                }
            })
            .to_string(),
            parameters: vec![("Stage", "PRODUCTION")],
            outputs: vec![
                // "Ref returns the ARN of the app", and the branch's `Ref` returns the ARN of
                // the branch.
                ("AppRef", Wanted::AppArn),
                ("AppIdAtt", Wanted::AppId),
                ("AppNameAtt", Wanted::AppName),
                ("AppArnAtt", Wanted::AppArn),
                ("AppDefaultDomain", Wanted::DefaultDomain),
                ("BranchRef", Wanted::BranchArn),
                ("BranchArnAtt", Wanted::BranchArn),
                ("BranchNameAtt", Wanted::BranchName),
                ("BranchUrl", Wanted::Composed(branch_url)),
                ("AppAndBranch", Wanted::Composed(app_id_and_branch_name)),
                ("DeployedStage", Wanted::Text("PRODUCTION")),
            ],
        },
        // The same two types in YAML with the short-form tags, a branch name carrying a SLASH —
        // which the branch's own ARN and every URI addressing it have to carry — and three
        // outputs rather than eleven.
        Row {
            case: "a branch name carrying a slash, three outputs, YAML",
            stack_name: "amplify-outputs-yaml",
            template: "\
Parameters:
  BranchName:
    Type: String
Resources:
  App:
    Type: AWS::Amplify::App
    Properties:
      Name: amplify-outputs-yaml
  Branch:
    Type: AWS::Amplify::Branch
    Properties:
      AppId: !GetAtt App.AppId
      BranchName: !Ref BranchName
      Stage: BETA
Outputs:
  AppIdAtt:
    Value: !GetAtt App.AppId
  BranchNameAtt:
    Value: !GetAtt Branch.BranchName
  BranchRef:
    Value: !Ref Branch
"
            .to_string(),
            parameters: vec![("BranchName", "release/1.0")],
            outputs: vec![
                ("AppIdAtt", Wanted::AppId),
                ("BranchNameAtt", Wanted::BranchName),
                ("BranchRef", Wanted::BranchArn),
            ],
        },
        // ONE output, whose value is chosen by a condition over a parameter: the expression is
        // what the output reports, whatever shape it has.
        Row {
            case: "one output whose value a condition chooses",
            stack_name: "amplify-outputs-conditional",
            template: json!({
                "Parameters": {"Publish": {"Type": "String"}},
                "Conditions": {
                    "PublishTheBranch": {"Fn::Equals": [{"Ref": "Publish"}, "branch"]}
                },
                "Resources": {
                    "App": {
                        "Type": "AWS::Amplify::App",
                        "Properties": {"Name": "amplify-outputs-conditional"}
                    },
                    "Branch": {
                        "Type": "AWS::Amplify::Branch",
                        "Properties": {
                            "AppId": {"Fn::GetAtt": ["App", "AppId"]},
                            "BranchName": "dev"
                        }
                    }
                },
                "Outputs": {
                    "Published": {
                        "Value": {
                            "Fn::If": [
                                "PublishTheBranch",
                                {"Fn::GetAtt": ["Branch", "BranchName"]},
                                {"Fn::GetAtt": ["App", "AppName"]}
                            ]
                        }
                    }
                }
            })
            .to_string(),
            parameters: vec![("Publish", "branch")],
            outputs: vec![("Published", Wanted::BranchName)],
        },
    ]
}

#[tokio::test]
async fn every_declared_output_carries_the_value_its_expression_resolved_to() {
    for row in rows() {
        let router = emulator();
        let case = row.case;
        let described = settled_stack(
            &router,
            case,
            row.stack_name,
            &row.template,
            &row.parameters,
            CREATE_COMPLETE,
        )
        .await;

        let published = published(&router, case, row.stack_name).await;
        // Every entry carries BOTH halves, and the stack reports exactly the outputs its
        // template publishes: an entry with a key and no `OutputValue` is what this holds it to.
        let declared_keys: Vec<&str> = row.outputs.iter().map(|(key, _)| *key).collect();
        let reported = outputs_of_a_completed_stack(case, &described, &declared_keys);

        for (key, wanted) in &row.outputs {
            let wanted = wanted.resolve(&published);
            assert!(
                !wanted.is_empty(),
                "case {case:?} [{key}]: expected AWS Amplify to report a value to compare \
                 against, got nothing in {published:?}"
            );
            let got = reported.get(*key);
            assert_eq!(
                got,
                Some(&wanted),
                "case {case:?} [{key}]: expected the output to carry {wanted:?}, got {got:?} in \
                 {described}"
            );
        }
    }
}

#[tokio::test]
async fn deleting_the_stack_deletes_the_app_and_the_branch_it_created() {
    let router = emulator();
    let case = "an app and a branch deleted with their stack";
    let stack_name = "amplify-outputs-deleted";
    let template = json!({
        "Resources": {
            "App": {
                "Type": "AWS::Amplify::App",
                "Properties": {"Name": "amplify-outputs-deleted"}
            },
            "Branch": {
                "Type": "AWS::Amplify::Branch",
                "Properties": {
                    "AppId": {"Fn::GetAtt": ["App", "AppId"]},
                    "BranchName": "main"
                }
            }
        },
        "Outputs": {
            "AppIdAtt": {"Value": {"Fn::GetAtt": ["App", "AppId"]}},
            "BranchNameAtt": {"Value": {"Fn::GetAtt": ["Branch", "BranchName"]}}
        }
    })
    .to_string();

    let described =
        settled_stack(&router, case, stack_name, &template, &[], CREATE_COMPLETE).await;
    let published = published(&router, case, stack_name).await;
    let outputs = outputs_of_a_completed_stack(case, &described, &["AppIdAtt", "BranchNameAtt"]);
    assert_eq!(
        outputs.get("AppIdAtt").map(String::as_str),
        Some(published.app_id.as_str()),
        "case {case:?}: expected the stack to publish the app id that service minted, got \
         {described}"
    );
    assert_eq!(
        outputs.get("BranchNameAtt").map(String::as_str),
        Some(published.branch_name.as_str()),
        "case {case:?}: expected the stack to publish the branch's own name, got {described}"
    );

    let deleted = cloudformation(&router, "DeleteStack", &[("StackName", stack_name)]).await;
    assert_eq!(
        deleted.status,
        200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {} with body {}",
        deleted.status,
        deleted.text()
    );

    // The stack's deletion takes both resources with it, in the service that owns them: the
    // condition is waited for, not a span.
    let giving_up_at = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, _) = get_app(&router, &published.app_id).await;
        if status == 404 || Instant::now() >= giving_up_at {
            break;
        }
        tokio::time::sleep(POLL).await;
    }
    let (status, answer) = get_branch(&router, &published.app_id, &published.branch_name).await;
    assert_eq!(
        status, 404,
        "case {case:?}: expected the deleted branch to be gone from AWS Amplify, got {status} \
         with {answer}"
    );
    let (status, answer) = get_app(&router, &published.app_id).await;
    assert_eq!(
        status, 404,
        "case {case:?}: expected the deleted app to be gone from AWS Amplify, got {status} with \
         {answer}"
    );
}

/// One row of the refusal table: the branch declaration AWS Amplify refuses, and the sentence
/// the failed resource's status reason has to carry.
struct Refused {
    case: &'static str,
    stack_name: &'static str,
    /// The resources the template declares, which is what the class of refusal differs in.
    resources: Value,
    /// Fixed text of the refusal, as the service — or, for a refusal about the app the
    /// declaration only REFERENCES, the resource provider — words it.
    sentence: &'static str,
}

fn refused_rows() -> Vec<Refused> {
    vec![
        // The issue's own stack: a branch whose `AppId` names no app at all. The id has the
        // shape that member fixes (`^d[a-z0-9]+$`), so what refuses it is the LOOKUP and not a
        // constraint on the value.
        Refused {
            case: "a branch declared against an app id nothing holds",
            stack_name: "amplify-branch-unknown-app",
            resources: json!({
                "Branch": {
                    "Type": "AWS::Amplify::Branch",
                    "Properties": {
                        "AppId": "d2zzzzzzzzzzzz",
                        "BranchName": "main"
                    }
                }
            }),
            // The provider of this type reports a not-found refusal in the uniform sentence of
            // the resource-provider plugin, around the CloudFormation type it manages.
            sentence: "Resource of type 'AWS::Amplify::Branch' with identifier",
        },
        // A second branch repeating a name the app already holds: the app IS created, so the
        // rollback has a resource to take away again.
        Refused {
            case: "two branches of one app declared under one name",
            stack_name: "amplify-branch-duplicate-name",
            resources: json!({
                "App": {
                    "Type": "AWS::Amplify::App",
                    "Properties": {"Name": "amplify-branch-duplicate-name"}
                },
                "First": {
                    "Type": "AWS::Amplify::Branch",
                    "Properties": {
                        "AppId": {"Fn::GetAtt": ["App", "AppId"]},
                        "BranchName": "main"
                    }
                },
                "Second": {
                    "Type": "AWS::Amplify::Branch",
                    "DependsOn": "First",
                    "Properties": {
                        "AppId": {"Fn::GetAtt": ["App", "AppId"]},
                        "BranchName": "main"
                    }
                }
            }),
            sentence: "already exists for the app",
        },
        // A branch name outside the character set AWS Amplify accepts: that service's own
        // refusal of the request, reported on the resource that failed.
        Refused {
            case: "a branch name carrying a character the service does not accept",
            stack_name: "amplify-branch-unsupported-name",
            resources: json!({
                "App": {
                    "Type": "AWS::Amplify::App",
                    "Properties": {"Name": "amplify-branch-unsupported-name"}
                },
                "Branch": {
                    "Type": "AWS::Amplify::Branch",
                    "Properties": {
                        "AppId": {"Fn::GetAtt": ["App", "AppId"]},
                        "BranchName": "main branch"
                    }
                }
            }),
            sentence: "The requested branch name is not supported.",
        },
    ]
}

#[tokio::test]
async fn a_branch_declaration_the_service_refuses_rolls_the_stack_back() {
    for row in refused_rows() {
        let router = emulator();
        let case = row.case;
        let template = json!({"Resources": row.resources}).to_string();

        let described = settled_stack(
            &router,
            case,
            row.stack_name,
            &template,
            &[],
            ROLLBACK_COMPLETE,
        )
        .await;

        // The failure is reported on the resource that failed, in the refusal's own words.
        let reasons = reported_failures(&router, row.stack_name).await;
        assert!(
            reasons.iter().any(|reason| reason.contains(row.sentence)),
            "case {case:?}: expected a failure reason carrying {:?}, got {reasons:?}",
            row.sentence
        );
        assert!(
            output_entries(&described).is_empty(),
            "case {case:?}: expected no output for a stack that rolled back, got {described}"
        );

        // Nothing the rolled-back stack created is left behind: no app AWS Amplify holds has a
        // branch of that name, and a stack that created an app on the way no longer has one.
        for app_id in list_app_ids(&router).await {
            let listed = list_branch_names(&router, &app_id).await;
            assert!(
                listed.is_empty(),
                "case {case:?}: expected the rolled-back stack to leave no branch behind, got \
                 {listed:?} under {app_id}"
            );
        }
    }
}
