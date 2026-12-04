// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that declares one of the two `AWS::ARCZonalShift::*` resource types
//! deploys: the configuration is applied through Amazon Application Recovery Controller's own
//! API, that service's own reads answer what the template asked for, deleting the stack takes
//! the configuration back off — and a declaration ARC REFUSES fails the resource with its own
//! refusal and rolls the stack back.
//!
//! RULE: **a resource type AWS publishes is one a template may declare, and a declaration of
//! it is deployed by calling the service that OWNS the type — so what a client reads back from
//! that service is what the template declared, what the stack's deletion takes away is what it
//! put in force, and what that service refuses is a FAILED RESOURCE rather than a
//! template-format error.** Two crates have to agree for that to hold (CloudFormation submits
//! the template and makes the calls, ARC Zonal Shift serves them), so the suite lives here: a
//! crate-local test can only ever see one side of it.
//!
//! Neither type is a resource a create mints. ARC models no operation that registers a managed
//! resource — the service that owns the load balancer or the Auto Scaling group does that — so
//! what a template declares is a configuration ARC holds ABOUT something that already exists:
//! the practice run configuration and zonal autoshift status of ONE managed resource, or the
//! ONE autoshift observer notification setting an account and Region hold. The managed
//! resources every row configures are read from ARC's own `ListManagedResources`, so a row
//! targets a resource that service really reports rather than an identifier written out here.
//!
//! The rows differ along what the rule generalises over: which of the two types is declared,
//! which records a zonal autoshift configuration states (the practice run configuration alone,
//! the status alone, both together), which value a status takes (both members of each enum),
//! the template spelling (JSON and YAML), and which managed resource the configuration is for.
//! The refusal rows differ along the CLASS of declaration ARC refuses: a status outside the
//! enum its model declares, and a resource ARC manages nothing under.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{form_encode, opt_element, outputs_of};

/// The region every request here is signed for, and so the region the stacks belong to.
const REGION: &str = "us-east-1";

/// The two resource types under test, spelled as AWS's own resource-type reference publishes
/// them.
const NOTIFICATION_STATUS_TYPE: &str = "AWS::ARCZonalShift::AutoshiftObserverNotificationStatus";
const ZONAL_AUTOSHIFT_CONFIGURATION_TYPE: &str = "AWS::ARCZonalShift::ZonalAutoshiftConfiguration";

/// The fixed form of the refusal a type CloudFormation does not know is answered with, which
/// no row here may ever see.
const UNRECOGNIZED_TYPES: &str = "Unrecognized resource types";

/// The statuses a stack operation settles in, and the suffix one still running carries.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const ROLLBACK_COMPLETE: &str = "ROLLBACK_COMPLETE";
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";
const IN_PROGRESS_SUFFIX: &str = "_IN_PROGRESS";

/// The two values both of this service's status enums admit
/// (`smithy_query(query="shape",shape="ZonalAutoshiftStatus,\
/// AutoshiftObserverNotificationStatus")`), and the one an account that never set the
/// notification setting reports.
const ENABLED: &str = "ENABLED";
const DISABLED: &str = "DISABLED";

/// How long a wait for a stack to reach a terminal status runs before the case fails, and how
/// often it looks again.
///
/// Generous: a stack's deployment makes further requests of this emulator, each with the span
/// the clock owes it, so the budget is far above anything that flow takes even on a host
/// running the whole workspace at once. Nothing is waited OUT — every wait looks again until
/// the condition holds.
const STACK_BUDGET: Duration = Duration::from_secs(120);
const LOOK: Duration = Duration::from_millis(25);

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
    router.register_service(
        service_com_amazonaws_arczonalshift_percdataplane::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request; the signature is never checked, since this router runs with request
/// authentication off.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (name, value) in members {
        body.push('&');
        body.push_str(&form_encode(name));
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

/// Call one ARC Zonal Shift operation over its restJson1 wire, on the URI its own `@http`
/// binding declares.
async fn arc(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let host = format!("arc-zonal-shift.{REGION}.amazonaws.com");
    let payload = body.map(ToString::to_string).unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", &host)
        .header("content-type", "application/json")
        .header("authorization", authorization("arc-zonal-shift"))
        .body(Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, answered)
}

/// Every managed resource ARC reports, in the order its own listing answers them: the
/// resources a row's declaration may configure, read from that service rather than written out
/// here.
async fn managed_resources(router: &MultiServiceRouter) -> Vec<String> {
    let (status, body) = arc(router, "GET", "/managedresources", None).await;
    assert_eq!(
        status, 200,
        "setup: ListManagedResources must answer 200, got {status} with {body}"
    );
    body.get("items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("arn").and_then(Value::as_str))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// What ARC reports for one managed resource: the whole `GetManagedResource` answer.
async fn managed_resource(router: &MultiServiceRouter, case: &str, identifier: &str) -> Value {
    let (status, body) = arc(
        router,
        "GET",
        &format!("/managedresources/{}", form_encode(identifier)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetManagedResource({identifier}) must answer 200, got {status} with \
         {body}"
    );
    body
}

/// The account's autoshift observer notification status, as ARC reports it.
async fn notification_status(router: &MultiServiceRouter, case: &str) -> String {
    let (status, body) = arc(router, "GET", "/autoshift-observer-notification", None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetAutoshiftObserverNotificationStatus must answer 200, got {status} \
         with {body}"
    );
    body.get("status")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: status is required, got {body}"))
        .to_string()
}

/// Submit a template and read the stack until it reports a status that is no longer in
/// progress, answering `(StackStatus, the whole DescribeStacks answer)`.
async fn deployed(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    template: &str,
) -> (String, String) {
    let (status, body) = cloudformation(
        router,
        "CreateStack",
        &[("StackName", stack), ("TemplateBody", template)],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack({stack}) — both \
         AWS::ARCZonalShift::* types are types a template may declare — got {status} with {body}"
    );
    assert!(
        !body.contains(UNRECOGNIZED_TYPES),
        "case {case:?}: expected the declared type to be recognised, got {body}"
    );
    settled(router, case, stack).await
}

/// Read one stack until it reports a status that is no longer in progress.
async fn settled(router: &MultiServiceRouter, case: &str, stack: &str) -> (String, String) {
    let started = Instant::now();
    loop {
        let (status, described) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks({stack}), got {status} with \
             {described}"
        );
        let reported = opt_element(&described, "StackStatus").unwrap_or_default();
        if !reported.ends_with(IN_PROGRESS_SUFFIX) {
            return (reported, described);
        }
        assert!(
            started.elapsed() < STACK_BUDGET,
            "case {case:?}: the deployment of {stack} never settled; last status {reported:?}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// Delete one stack and read it until its deletion has settled, answering the status it
/// settled in — `DELETE_COMPLETE` for a stack CloudFormation no longer holds, which
/// `DescribeStacks` by NAME stops answering for, so a stack that has gone reports as deleted.
async fn deleted(router: &MultiServiceRouter, case: &str, stack: &str) -> String {
    let (status, body) = cloudformation(router, "DeleteStack", &[("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack({stack}), got {status} with {body}"
    );
    let started = Instant::now();
    loop {
        let (status, described) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
        if status != 200 {
            return DELETE_COMPLETE.to_string();
        }
        let reported = opt_element(&described, "StackStatus").unwrap_or_default();
        if !reported.ends_with(IN_PROGRESS_SUFFIX) {
            return reported;
        }
        assert!(
            started.elapsed() < STACK_BUDGET,
            "case {case:?}: the deletion of {stack} never settled; last status {reported:?}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// The practice run configuration a row declares, as a template states one: the outcome alarms
/// its contract requires, with the blocking alarms, blocked windows and blocked dates a row
/// adds to them.
///
/// Source for the members: `smithy_query(query="shape",shape="PracticeRunConfiguration")` on
/// the ARC model, whose members are these property names with their initial letters
/// lower-cased; a `ControlCondition` is the `Type`/`AlarmIdentifier` pair the same way.
fn practice_run_configuration(suffix: &str, states_more: bool) -> Value {
    let alarm = |name: &str| {
        json!({
            "Type": "CLOUDWATCH",
            "AlarmIdentifier": format!(
                "arn:aws:cloudwatch:{REGION}:{}:alarm:{name}",
                engine::emulator_account_id()
            ),
        })
    };
    let mut configuration = json!({ "OutcomeAlarms": [alarm(&format!("outcome-{suffix}"))] });
    if states_more {
        configuration["BlockingAlarms"] = json!([alarm(&format!("blocking-{suffix}"))]);
        // One window of a single day, in the form the member's own `@pattern` fixes:
        // `^(Mon|Tue|Wed|Thu|Fri|Sat|Sun):[0-9]{2}:[0-9]{2}-(…):[0-9]{2}:[0-9]{2}$`
        // (`smithy_query(query="shape",shape="BlockedWindows")`), and one calendar date in the
        // `YYYY-MM-DD` its sibling's pattern fixes.
        configuration["BlockedWindows"] = json!(["Mon:18:30-Mon:19:30"]);
        configuration["BlockedDates"] = json!(["2026-12-25"]);
    }
    configuration
}

/// One row of the deploy table: what the declaration states, and what ARC must report for the
/// resource it configures once the stack has completed.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// Which managed resource of ARC's own listing the configuration is for.
    target: usize,
    /// The status the declaration asks for, where it states one.
    status: Option<&'static str>,
    /// Whether the declaration states a practice run configuration, and whether that
    /// configuration states more than the alarms it must.
    practice_run: Option<bool>,
    /// Whether the body is written in YAML rather than JSON.
    yaml: bool,
}

/// The deploy table. A status of `ENABLED` is only admitted where a practice run configuration
/// is in place — "practice runs must be configured for zonal autoshift to be enabled" — so
/// every row asking for it states one.
const ROWS: &[Row] = &[
    Row {
        case: "the practice run configuration alone",
        stack: "arc-zonal-shift-practice-run",
        target: 0,
        status: None,
        practice_run: Some(false),
        yaml: false,
    },
    Row {
        case: "the status alone, disabled",
        stack: "arc-zonal-shift-status-only",
        target: 1,
        status: Some(DISABLED),
        practice_run: None,
        yaml: false,
    },
    Row {
        case: "both records, with autoshift enabled",
        stack: "arc-zonal-shift-enabled",
        target: 2,
        status: Some(ENABLED),
        practice_run: Some(true),
        yaml: false,
    },
    Row {
        case: "both records in the YAML spelling, with autoshift disabled",
        stack: "arc-zonal-shift-yaml",
        target: 0,
        status: Some(DISABLED),
        practice_run: Some(false),
        yaml: true,
    },
];

/// The template one row of [`ROWS`] deploys, in the spelling the row asks for.
fn configuration_template(row: &Row, identifier: &str) -> String {
    if row.yaml {
        return yaml_configuration_template(row, identifier);
    }
    let mut properties = json!({ "ResourceIdentifier": identifier });
    if let Some(status) = row.status {
        properties["ZonalAutoshiftStatus"] = json!(status);
    }
    if let Some(states_more) = row.practice_run {
        properties["PracticeRunConfiguration"] = practice_run_configuration(row.stack, states_more);
    }
    json!({
        "Resources": {
            "Configuration": {
                "Type": ZONAL_AUTOSHIFT_CONFIGURATION_TYPE,
                "Properties": properties,
            },
        },
        "Outputs": { "ConfigurationRef": { "Value": { "Ref": "Configuration" } } },
    })
    .to_string()
}

/// The same stack written in YAML, with the short-form intrinsic a YAML body states a `Ref`
/// with: the body a client writes by hand, which the template reader has to accept as the JSON
/// one beside it.
fn yaml_configuration_template(row: &Row, identifier: &str) -> String {
    let status = row.status.unwrap_or(DISABLED);
    let configuration = practice_run_configuration(row.stack, false);
    let outcome_alarm = configuration["OutcomeAlarms"][0]["AlarmIdentifier"]
        .as_str()
        .expect("the row states an outcome alarm")
        .to_string();
    format!(
        "\
Resources:
  Configuration:
    Type: {ZONAL_AUTOSHIFT_CONFIGURATION_TYPE}
    Properties:
      ResourceIdentifier: {identifier}
      ZonalAutoshiftStatus: {status}
      PracticeRunConfiguration:
        OutcomeAlarms:
          - Type: CLOUDWATCH
            AlarmIdentifier: {outcome_alarm}
Outputs:
  ConfigurationRef:
    Value: !Ref Configuration
"
    )
}

#[tokio::test]
async fn a_deployed_stack_applies_the_zonal_autoshift_configuration_arc_reports() {
    for row in ROWS {
        let router = build_router();
        let case = row.case;
        let targets = managed_resources(&router).await;
        assert!(
            targets.len() > row.target,
            "case {case:?}: ARC must report a managed resource at {}, got {targets:?}",
            row.target
        );
        let identifier = &targets[row.target];

        // Before the stack: the resource ARC manages holds no practice run configuration and
        // no caller has enabled autoshift for it, so a change the stack makes is visible as a
        // change away from that.
        let before = managed_resource(&router, case, identifier).await;
        assert!(
            before.get("practiceRunConfiguration").is_none(),
            "case {case:?}: the target must start with no practice run configuration, got \
             {before}"
        );

        let template = configuration_template(row, identifier);
        let (status, described) = deployed(&router, case, row.stack, &template).await;
        assert_eq!(
            status, CREATE_COMPLETE,
            "case {case:?}: expected the create to complete, got {described}"
        );

        // The identity is the resource the configuration is FOR: "the identifier is the Amazon
        // Resource Name (ARN) for the resource", which is what this type's `Ref` returns.
        let outputs: BTreeMap<String, String> = outputs_of(&described);
        assert_eq!(
            outputs.get("ConfigurationRef").map(String::as_str),
            Some(identifier.as_str()),
            "case {case:?}: expected the Ref to resolve to the managed resource's identifier, \
             got {outputs:?}"
        );

        // What ARC itself reports for the resource is what the template declared.
        let reported = managed_resource(&router, case, identifier).await;
        assert_eq!(
            reported.get("zonalAutoshiftStatus").and_then(Value::as_str),
            Some(row.status.unwrap_or(DISABLED)),
            "case {case:?}: expected ARC to report the declared autoshift status, got {reported}"
        );
        match row.practice_run {
            None => assert!(
                reported.get("practiceRunConfiguration").is_none(),
                "case {case:?}: a declaration stating no practice run configuration must leave \
                 the resource with none, got {reported}"
            ),
            Some(states_more) => {
                let held = reported
                    .get("practiceRunConfiguration")
                    .unwrap_or_else(|| panic!("case {case:?}: no practiceRunConfiguration in {reported}"));
                let declared = practice_run_configuration(row.stack, states_more);
                let outcome = declared["OutcomeAlarms"][0]["AlarmIdentifier"]
                    .as_str()
                    .expect("the row states an outcome alarm");
                assert_eq!(
                    held["outcomeAlarms"][0]["alarmIdentifier"].as_str(),
                    Some(outcome),
                    "case {case:?}: expected ARC to hold the declared outcome alarm, got {held}"
                );
                assert_eq!(
                    held["blockedWindows"].as_array().map(Vec::len).unwrap_or(0),
                    declared["BlockedWindows"]
                        .as_array()
                        .map(Vec::len)
                        .unwrap_or(0),
                    "case {case:?}: expected ARC to hold the declared blocked windows, got {held}"
                );
            }
        }

        // Deleting the stack takes the configuration back off: the authorization the stack
        // granted is withdrawn and the practice run configuration it created is gone, while
        // the managed resource itself — which no stack created — is still ARC's.
        let deletion = deleted(&router, case, row.stack).await;
        assert_eq!(
            deletion, DELETE_COMPLETE,
            "case {case:?}: expected the stack's deletion to complete, got {deletion:?}"
        );
        let after = managed_resource(&router, case, identifier).await;
        assert_eq!(
            after.get("zonalAutoshiftStatus").and_then(Value::as_str),
            Some(DISABLED),
            "case {case:?}: expected the stack's deletion to withdraw the authorization, got \
             {after}"
        );
        assert!(
            after.get("practiceRunConfiguration").is_none(),
            "case {case:?}: expected the stack's deletion to take the practice run \
             configuration away, got {after}"
        );
    }
}

#[tokio::test]
async fn a_deployed_stack_puts_the_accounts_notification_setting_in_force() {
    // The resource IS the account's opt-in, so what a create puts in force is the opted-in
    // value. The rows differ along the template SPELLING and along how many times the account
    // is opted in and out again — what is pinned is that the declared setting reaches the
    // account and that the stack's deletion takes it back off, not one transition.
    let bodies: [(&str, &str, String); 2] = [
        (
            "the JSON spelling",
            "arc-observer-notification-json",
            json!({
                "Resources": {
                    "Notification": {
                        "Type": NOTIFICATION_STATUS_TYPE,
                        "Properties": { "Status": ENABLED },
                    },
                },
                "Outputs": {
                    "NotificationRef": { "Value": { "Ref": "Notification" } },
                    "AccountId": { "Value": { "Fn::GetAtt": ["Notification", "AccountId"] } },
                    "NotificationRegion": {
                        "Value": { "Fn::GetAtt": ["Notification", "Region"] }
                    },
                },
            })
            .to_string(),
        ),
        (
            "the YAML spelling, with the short-form intrinsics",
            "arc-observer-notification-yaml",
            format!(
                "\
Resources:
  Notification:
    Type: {NOTIFICATION_STATUS_TYPE}
    Properties:
      Status: {ENABLED}
Outputs:
  NotificationRef:
    Value: !Ref Notification
  AccountId:
    Value: !GetAtt Notification.AccountId
  NotificationRegion:
    Value: !GetAtt Notification.Region
"
            ),
        ),
    ];

    for (case, stack, template) in &bodies {
        let router = build_router();
        // Twice over on one account: the second round starts from the un-opted-in value the
        // first round's deletion put back, so what is asserted is the rule rather than the
        // state one deployment happened to find.
        for round in 0..2 {
            let case = format!("{case}, round {round}");
            let (status, described) = deployed(&router, &case, stack, template).await;
            assert_eq!(
                status, CREATE_COMPLETE,
                "case {case:?}: expected the create to complete, got {described}"
            );
            assert_eq!(
                notification_status(&router, &case).await,
                ENABLED,
                "case {case:?}: expected ARC to report the declared setting"
            );

            // The identity is the ACCOUNT and the REGION whose setting it is: the call takes no
            // identifier at all, so those two are what name one, and they are what the type
            // publishes beside the identity its `Ref` returns.
            let outputs: BTreeMap<String, String> = outputs_of(&described);
            let account_id = engine::emulator_account_id().to_string();
            assert_eq!(
                outputs.get("AccountId"),
                Some(&account_id),
                "case {case:?}: expected the account whose setting it is, got {outputs:?}"
            );
            assert_eq!(
                outputs.get("NotificationRegion").map(String::as_str),
                Some(REGION),
                "case {case:?}: expected the Region whose setting it is, got {outputs:?}"
            );
            assert_eq!(
                outputs.get("NotificationRef").map(String::as_str),
                Some(format!("{account_id}|{REGION}").as_str()),
                "case {case:?}: expected the Ref to resolve to the account and Region, got \
                 {outputs:?}"
            );

            // Deleting the stack puts the un-opted-in value back: the account always holds a
            // setting, so what the deletion means is the value it had before any stack
            // declared it.
            let deletion = deleted(&router, &case, stack).await;
            assert_eq!(
                deletion, DELETE_COMPLETE,
                "case {case:?}: expected the stack's deletion to complete, got {deletion:?}"
            );
            assert_eq!(
                notification_status(&router, &case).await,
                DISABLED,
                "case {case:?}: expected the stack's deletion to put the un-opted-in value back"
            );
        }
    }
}

#[tokio::test]
async fn a_second_stack_cannot_take_over_the_accounts_notification_setting() {
    // The account holds ONE setting, and the resource IS that account's opt-in: a second
    // declaration names the same resource rather than a new one, so a stack that would take
    // over the opt-in another stack holds fails on that resource and rolls back — while the
    // setting the first stack put in force is left exactly as it was.
    let router = build_router();
    let case = "a second stack over an account already opted in";
    let template = |status: &str| {
        json!({
            "Resources": {
                "Notification": {
                    "Type": NOTIFICATION_STATUS_TYPE,
                    "Properties": { "Status": status },
                },
            },
        })
        .to_string()
    };

    let (status, described) = deployed(&router, case, "arc-observer-first", &template(ENABLED)).await;
    assert_eq!(
        status, CREATE_COMPLETE,
        "case {case:?}: the first stack must complete, got {described}"
    );

    // Twice over, and from two stacks of different names: what decides a second stack is the
    // opt-in the first one holds rather than which stack or how many came before.
    for round in 0..2 {
        let stack = format!("arc-observer-second-{round}");
        let (status, described) = deployed(&router, case, &stack, &template(ENABLED)).await;
        assert_eq!(
            status, ROLLBACK_COMPLETE,
            "case {case:?} round {round}: expected the second stack to fail on the resource the \
             first stack holds, got {described}"
        );
        assert_eq!(
            notification_status(&router, case).await,
            ENABLED,
            "case {case:?} round {round}: expected the setting the first stack put in force to \
             be left alone"
        );
    }
}

/// One row of the refusal table: a declaration ARC refuses, and the class of value that makes
/// it one.
struct Refused {
    case: &'static str,
    stack: &'static str,
    resource_type: &'static str,
    properties: fn(&str) -> Value,
}

/// The declarations ARC refuses. Each must fail the RESOURCE and roll the stack back, carrying
/// that service's own refusal — never the template-format error a type CloudFormation does not
/// know is refused with, and never a stack that completed while nothing was applied.
const REFUSED: &[Refused] = &[
    Refused {
        case: "a notification status outside the enum the model declares",
        stack: "arc-observer-notification-invalid",
        resource_type: NOTIFICATION_STATUS_TYPE,
        properties: |_| json!({ "Status": "NOT_A_STATUS" }),
    },
    Refused {
        case: "a notification status the enum admits in the wrong case",
        stack: "arc-observer-notification-lowercase",
        resource_type: NOTIFICATION_STATUS_TYPE,
        properties: |_| json!({ "Status": "enabled" }),
    },
    Refused {
        case: "a notification status the type's schema does not state (the un-opted-in value)",
        stack: "arc-observer-notification-disabled-create",
        resource_type: NOTIFICATION_STATUS_TYPE,
        properties: |_| json!({ "Status": DISABLED }),
    },
    Refused {
        case: "a zonal autoshift status outside the enum the model declares",
        stack: "arc-zonal-autoshift-invalid-status",
        resource_type: ZONAL_AUTOSHIFT_CONFIGURATION_TYPE,
        properties: |identifier| {
            json!({ "ResourceIdentifier": identifier, "ZonalAutoshiftStatus": "ON" })
        },
    },
    Refused {
        case: "autoshift enabled for a resource with no practice run configuration",
        stack: "arc-zonal-autoshift-no-practice-run",
        resource_type: ZONAL_AUTOSHIFT_CONFIGURATION_TYPE,
        properties: |identifier| {
            json!({ "ResourceIdentifier": identifier, "ZonalAutoshiftStatus": ENABLED })
        },
    },
    Refused {
        case: "a resource ARC manages nothing under",
        stack: "arc-zonal-autoshift-unmanaged",
        resource_type: ZONAL_AUTOSHIFT_CONFIGURATION_TYPE,
        properties: |_| {
            json!({
                "ResourceIdentifier":
                    "arn:aws:elasticloadbalancing:us-east-1:000000000000:loadbalancer/app/nothing/0123456789abcdef",
                "ZonalAutoshiftStatus": DISABLED,
            })
        },
    },
];

#[tokio::test]
async fn a_declaration_arc_refuses_rolls_the_stack_back() {
    for row in REFUSED {
        let router = build_router();
        let case = row.case;
        let targets = managed_resources(&router).await;
        let identifier = targets
            .first()
            .unwrap_or_else(|| panic!("case {case:?}: ARC must report a managed resource"));
        let held = notification_status(&router, case).await;
        let template = json!({
            "Resources": {
                "Declared": {
                    "Type": row.resource_type,
                    "Properties": (row.properties)(identifier),
                },
            },
            "Outputs": { "DeclaredRef": { "Value": { "Ref": "Declared" } } },
        })
        .to_string();

        let (status, described) = deployed(&router, case, row.stack, &template).await;
        assert_eq!(
            status, ROLLBACK_COMPLETE,
            "case {case:?}: expected the failed create to be rolled back rather than report a \
             configuration ARC never applied, got {described}"
        );
        assert!(
            outputs_of(&described).is_empty(),
            "case {case:?}: expected no output for a resource nothing configured, got {described}"
        );

        // And nothing was left applied: the account's setting is the value it held, and the
        // managed resource holds no practice run configuration.
        assert_eq!(
            notification_status(&router, case).await,
            held,
            "case {case:?}: expected a refused declaration to leave the account's setting at \
             {held}"
        );
        let reported = managed_resource(&router, case, identifier).await;
        assert!(
            reported.get("practiceRunConfiguration").is_none(),
            "case {case:?}: expected a refused declaration to leave the resource unconfigured, \
             got {reported}"
        );
    }
}
