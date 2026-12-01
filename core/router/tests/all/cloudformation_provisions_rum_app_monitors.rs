// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that declares an `AWS::RUM::AppMonitor` deploys: the app monitor is
//! created in CloudWatch RUM itself, under the name the template states, so `GetAppMonitor`
//! resolves it, the stack's `Fn::GetAtt Id` output is the id RUM minted for it,
//! `ListTagsForResource` on its ARN reports the tags the stack gave it, and its DATA PLANE
//! accepts `PutRumEvents` for that id. A re-declared property reaches the monitor that
//! exists, deleting the stack takes it away, and a declaration RUM REFUSES fails the resource
//! with that service's own refusal and rolls the stack back.
//!
//! The rule under test: **a resource type Amazon Web Services publishes is one a template may
//! declare, and a declaration of it is deployed by calling the service that OWNS the type — so
//! what the stack publishes is a handle that service resolves, and what that service refuses
//! is a FAILED RESOURCE rather than a stack that reports success over a resource nothing
//! created.** Two crates have to agree for that to hold (CloudFormation submits the template
//! and makes the call, CloudWatch RUM serves it), so the suite lives here: a crate-local test
//! can only ever see one side of it.
//!
//! The rows of the deploy table differ along what the rule generalises over: the monitor's
//! NAME (one of the shortest the modelled `^(?!\.)[\.\-_#A-Za-z0-9]+$` admits, one carrying
//! the punctuation that class lists, one the template leaves to CloudFormation), which form of
//! domain authority the declaration states (`Domain`, and the `DomainList` that replaces it),
//! the configuration it carries (the cookies flag, a sampling rate of its own, the telemetry
//! list), whether the CloudWatch Logs copy is on, the tag set (none,
//! declared, and declared beside the stack's own), the template spelling (JSON with long-form
//! intrinsics, YAML with the short-form tags) and the Region the stack is deployed in.
//!
//! The stack's own transitions are driven through the store's clock
//! ([`crate::cloudformation_stack_clock::settle_the_stacks`]) rather than waited for, so no row
//! here races the host.

use std::collections::BTreeMap;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudformation_stack_clock::settle_the_stacks;
use crate::query_wire::{elements, form_encode, is_minted_uuid, opt_element, outputs_of,
    physical_ids_of};

/// The resource type under test, as a template declares it.
const RUM_APP_MONITOR: &str = "AWS::RUM::AppMonitor";

/// The logical id every template below gives its monitor, so each published value is read off
/// the resource it belongs to.
const MONITOR_LOGICAL_ID: &str = "Monitor";

/// The output keys every template publishes: the monitor's `Ref` ("Ref returns the app
/// monitor name") and the `Id` its one `Fn::GetAtt` reads.
const REF_OUTPUT: &str = "MonitorRef";
const ID_OUTPUT: &str = "MonitorId";

/// The refusal a type CloudFormation does not know is answered with, which no row here may
/// ever see: the whole point of the rule is that a published type is not a template-format
/// error.
const UNRECOGNIZED_TYPES: &str = "Unrecognized resource types";

/// The code CloudWatch RUM answers for an app monitor it does not hold, which is what a read
/// of a monitor a failed or deleted stack left nothing of must carry.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// The account id this emulator mints, which every ARN it builds carries.
const ACCOUNT: &str = "000000000000";

/// The stack-level tag set a deploy row supplies, which CloudFormation propagates to the
/// resources the stack creates.
const STACK_TAG: (&str, &str) = ("Stack", "rum-suite");

/// The ARN RUM derives for the monitor `name` of `region`, which its tagging frontend
/// addresses the monitor by.
fn monitor_arn(region: &str, name: &str) -> String {
    format!("arn:aws:rum:{region}:{ACCOUNT}:appmonitor/{name}")
}

/// The emulator with the three services this suite exercises, mounted on ONE engine exactly
/// as `core/router/src/lib.rs` mounts them, with the engine the stack clock is driven through.
///
/// CloudWatch Logs is there because a monitor whose declaration turns `CwLogEnabled` on
/// provisions its vended log group by calling that service in process.
fn build_router_and_engine() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_rum_rum::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    (router, engine)
}

/// A SigV4 `Authorization` header whose credential scope names `service` in `region`, which is
/// what routes the request and what each handler reads its Region from. The signature is never
/// checked: this router runs with request authentication off.
fn authorization(service: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation action over its awsQuery wire, signed for `region`.
async fn cloudformation(
    router: &MultiServiceRouter,
    region: &str,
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
        .header("host", format!("cloudformation.{region}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation", region))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Call one CloudWatch RUM operation over its own restJson1 wire, signed for `region` — the
/// call a client of that service makes for the monitor a stack published.
async fn rum(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = match body {
        Some(value) => Bytes::from(serde_json::to_vec(&value).expect("a serializable body")),
        None => Bytes::new(),
    };
    let request = http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", format!("rum.{region}.amazonaws.com"))
        .header("content-type", "application/json")
        .header("authorization", authorization("rum", region))
        .body(payload)
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
    (status, parsed)
}

/// `GetAppMonitor` for `name`, whose own name travels as ONE path segment — a name carrying a
/// character that is structure in a URI (the `#` the modelled pattern admits) is escaped, as
/// an SDK escapes an `@httpLabel`.
async fn get_app_monitor(router: &MultiServiceRouter, region: &str, name: &str) -> (u16, Value) {
    rum(
        router,
        region,
        "GET",
        &format!("/appmonitor/{}", form_encode(name)),
        None,
    )
    .await
}

/// `ListTagsForResource` for the monitor ARN `arn`, as a sorted Rust map — the tag read a
/// client makes of a deployed monitor.
async fn listed_tags(
    router: &MultiServiceRouter,
    region: &str,
    case: &str,
    arn: &str,
) -> BTreeMap<String, String> {
    let (status, body) = rum(
        router,
        region,
        "GET",
        &format!("/tags/{}", form_encode(arn)),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected ListTagsForResource to answer 200 for {arn}, got {status} with \
         body {body}"
    );
    body.get("Tags")
        .and_then(Value::as_object)
        .map(|tags| {
            tags.iter()
                .map(|(key, value)| {
                    (
                        key.clone(),
                        value.as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The modelled error code a restJson1 answer carries (`__type`), without the namespace it may
/// be qualified with.
fn error_code(payload: &Value) -> String {
    payload
        .get("__type")
        .and_then(Value::as_str)
        .map(|code| code.rsplit(['#', ':']).next().unwrap_or(code).to_string())
        .unwrap_or_default()
}

/// One batch of telemetry for the monitor whose id is `id`, as the web client sends it: the
/// data plane addresses a monitor by the ID that service minted (`POST /appmonitors/{Id}/`),
/// which is the handle the stack's `Fn::GetAtt Id` published.
fn rum_events_body(id: &str) -> Value {
    json!({
        "BatchId": "11111111-2222-4333-8444-555555555555",
        "AppMonitorDetails": {"name": "deployed", "id": id, "version": "1.0.0"},
        "UserDetails": {
            "userId": "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee",
            "sessionId": "ffffffff-eeee-4ddd-8ccc-bbbbbbbbbbbb",
        },
        "RumEvents": [{
            "id": "12345678-1234-4234-8234-123456789012",
            "timestamp": 1_704_067_200,
            "type": "com.amazon.rum.page_view_event",
            "metadata": "{\"version\":\"1.0.0\"}",
            "details": "{\"pageId\":\"/home\"}",
        }],
    })
}

/// One row of the deploy table: a stack declaring one app monitor, and what RUM must then hold
/// for it.
struct Row {
    case: &'static str,
    /// The Region the row deploys in, which is the Region the monitor lives in: an app monitor
    /// is a regional resource of that service.
    region: &'static str,
    /// The `Name` the declaration states, or `None` for a declaration that leaves the name to
    /// CloudFormation.
    name: Option<&'static str>,
    /// The domain authority the declaration states, in one of the two forms the type publishes.
    domain: Option<&'static str>,
    domain_list: Option<&'static [&'static str]>,
    /// Whether the declaration turns the CloudWatch Logs copy on.
    cw_log_enabled: bool,
    /// The `AppMonitorConfiguration` the declaration carries.
    configuration: fn() -> Value,
    /// The tags the declaration itself states.
    tags: &'static [(&'static str, &'static str)],
    /// Whether the stack operation supplies a stack-level tag set to propagate.
    stack_tags: bool,
    /// The template spelling.
    template: fn(&Row, &str) -> String,
}

/// The properties a row declares, as the template's `Properties` object.
fn properties(row: &Row) -> Value {
    let mut properties = serde_json::Map::new();
    if let Some(name) = row.name {
        properties.insert("Name".to_string(), json!(name));
    }
    if let Some(domain) = row.domain {
        properties.insert("Domain".to_string(), json!(domain));
    }
    if let Some(domains) = row.domain_list {
        properties.insert("DomainList".to_string(), json!(domains));
    }
    properties.insert("CwLogEnabled".to_string(), json!(row.cw_log_enabled));
    properties.insert("AppMonitorConfiguration".to_string(), (row.configuration)());
    if !row.tags.is_empty() {
        properties.insert(
            "Tags".to_string(),
            Value::Array(
                row.tags
                    .iter()
                    .map(|(key, value)| json!({"Key": key, "Value": value}))
                    .collect(),
            ),
        );
    }
    Value::Object(properties)
}

/// The JSON spelling of a row's template, with long-form intrinsics in its outputs.
fn json_template(row: &Row, _name: &str) -> String {
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "one CloudWatch RUM app monitor",
        "Resources": {
            MONITOR_LOGICAL_ID: {"Type": RUM_APP_MONITOR, "Properties": properties(row)},
        },
        "Outputs": {
            REF_OUTPUT: {"Value": {"Ref": MONITOR_LOGICAL_ID}},
            ID_OUTPUT: {"Value": {"Fn::GetAtt": [MONITOR_LOGICAL_ID, "Id"]}},
        },
    })
    .to_string()
}

/// The YAML spelling of the same template, with the short-form intrinsic tags — the properties
/// written as a YAML flow mapping, which a YAML parser reads exactly as the JSON object it is.
fn yaml_template(row: &Row, _name: &str) -> String {
    format!(
        "\
Resources:
  {MONITOR_LOGICAL_ID}:
    Type: {RUM_APP_MONITOR}
    Properties: {properties}
Outputs:
  {REF_OUTPUT}:
    Value: !Ref {MONITOR_LOGICAL_ID}
  {ID_OUTPUT}:
    Value: !GetAtt {MONITOR_LOGICAL_ID}.Id
",
        properties = properties(row)
    )
}

/// The configuration the issue's own stack declares: cookies on, every session sampled.
fn full_sampling() -> Value {
    json!({"AllowCookies": true, "SessionSampleRate": 1})
}

fn deploy_rows() -> Vec<Row> {
    vec![
        // The issue's own stack: a named monitor with `Domain`, the CloudWatch Logs copy off,
        // cookies on and every session sampled, in JSON with long-form intrinsics.
        Row {
            case: "a named monitor with Domain, AllowCookies and the full sampling rate",
            region: "us-west-2",
            name: Some("sim-rum-cfn-monitor"),
            domain: Some("localhost"),
            domain_list: None,
            cw_log_enabled: false,
            configuration: full_sampling,
            tags: &[],
            stack_tags: false,
            template: json_template,
        },
        // The other form of domain authority, a sampling rate of its own, the telemetry list,
        // the CloudWatch Logs copy ON, a declared tag set beside the stack's own, and the YAML
        // spelling.
        Row {
            case: "a DomainList, a quarter sampling rate, telemetries, CwLogEnabled and tags",
            region: "us-east-1",
            name: Some("sim.rum-cfn_monitor#2"),
            domain: None,
            domain_list: Some(&["a.example.com", "b.example.com"]),
            cw_log_enabled: true,
            configuration: || {
                json!({
                    "AllowCookies": false,
                    "SessionSampleRate": 0.25,
                    "Telemetries": ["errors", "performance"],
                })
            },
            tags: &[("Owner", "web")],
            stack_tags: true,
            template: yaml_template,
        },
        // A declaration that leaves the NAME to CloudFormation, in a third Region: what the
        // stack publishes is the name it computed, and RUM has to hold the monitor under it.
        Row {
            case: "a declaration that states no Name at all",
            region: "eu-west-1",
            name: None,
            domain: Some("shop.example.com"),
            domain_list: None,
            cw_log_enabled: false,
            configuration: || json!({"AllowCookies": true, "SessionSampleRate": 0.5}),
            tags: &[("Team", "storefront")],
            stack_tags: true,
            template: json_template,
        },
    ]
}

/// One stack a case submits: what the case is called, where it is deployed, the template, and
/// the two facts the submission itself carries — whether it supplies the stack-level tag set,
/// and how many transitions the operation owes on the stack's own clock (a failed create owes
/// its conclusion and then the rollback that conclusion makes due).
struct Submission<'a> {
    case: &'a str,
    region: &'a str,
    stack_name: &'a str,
    template: &'a str,
    stack_tags: bool,
    settles: usize,
}

/// Submit a template, drive the stack's clock past the transitions the operation owes, and
/// answer the `DescribeStacks` body.
async fn create_and_settle(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    submission: &Submission<'_>,
) -> String {
    let Submission {
        case,
        region,
        stack_name,
        template,
        stack_tags,
        settles,
    } = *submission;
    let mut members: Vec<(&str, &str)> = vec![
        ("StackName", stack_name),
        ("TemplateBody", template),
    ];
    if stack_tags {
        members.push(("Tags.member.1.Key", STACK_TAG.0));
        members.push(("Tags.member.1.Value", STACK_TAG.1));
    }
    let (status, body) = cloudformation(router, region, "CreateStack", &members).await;
    assert!(
        !body.contains(UNRECOGNIZED_TYPES),
        "case {case:?}: expected {RUM_APP_MONITOR} to be a type a template may declare, got {body}"
    );
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );
    for _ in 0..settles {
        settle_the_stacks(router, engine, case).await;
    }
    let (status, described) =
        cloudformation(router, region, "DescribeStacks", &[("StackName", stack_name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with body {described}"
    );
    described
}

#[tokio::test]
async fn a_deployed_stack_creates_the_app_monitor_rum_serves() {
    for (index, row) in deploy_rows().into_iter().enumerate() {
        let (router, engine) = build_router_and_engine();
        let case = row.case;
        let stack_name = format!("rum-monitor-stack-{index}");
        let template = (row.template)(&row, &stack_name);
        let described = create_and_settle(
            &router,
            &engine,
            &Submission {
                case,
                region: row.region,
                stack_name: &stack_name,
                template: &template,
                stack_tags: row.stack_tags,
                settles: 1,
            },
        )
        .await;
        assert_eq!(
            opt_element(&described, "StackStatus").as_deref(),
            Some("CREATE_COMPLETE"),
            "case {case:?}: expected the create to complete, got {described}"
        );

        // `Ref` returns the app monitor NAME, which is the resource's physical id; the one
        // `Fn::GetAtt` the type publishes returns the id RUM minted.
        let outputs = outputs_of(&described);
        let name = outputs
            .get(REF_OUTPUT)
            .unwrap_or_else(|| panic!("case {case:?}: no {REF_OUTPUT} output in {described}"))
            .clone();
        if let Some(declared) = row.name {
            assert_eq!(
                name, declared,
                "case {case:?}: expected the declared name to be what Ref returns"
            );
        }
        let published_id = outputs
            .get(ID_OUTPUT)
            .unwrap_or_else(|| panic!("case {case:?}: no {ID_OUTPUT} output in {described}"))
            .clone();
        assert!(
            is_minted_uuid(&published_id),
            "case {case:?}: expected the published Id to have the form RUM's AppMonitorId \
             models, got {published_id:?}"
        );
        let physical = physical_ids_of(&(cloudformation(
            &router,
            row.region,
            "DescribeStackResources",
            &[("StackName", &stack_name)],
        )
        .await)
            .1);
        assert_eq!(
            physical.get(MONITOR_LOGICAL_ID).map(String::as_str),
            Some(name.as_str()),
            "case {case:?}: expected the resource's physical id to be the monitor's name, got \
             {physical:?}"
        );

        // The monitor really is in CloudWatch RUM, under that name, with the declaration's own
        // configuration — and the id the stack published is the one that service reports.
        let (status, read) = get_app_monitor(&router, row.region, &name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected RUM to serve the published monitor, got {status} with body \
             {read}"
        );
        let monitor = &read["AppMonitor"];
        assert_eq!(
            monitor["Id"].as_str(),
            Some(published_id.as_str()),
            "case {case:?}: expected the stack's Id output to be the id RUM reports, got {read}"
        );
        assert_eq!(
            monitor["Name"].as_str(),
            Some(name.as_str()),
            "case {case:?}: expected the monitor to be held under the published name, got {read}"
        );
        assert_eq!(
            monitor["Domain"].as_str(),
            row.domain,
            "case {case:?}: expected the declared Domain, got {read}"
        );
        let declared_list: Option<Vec<&str>> = row.domain_list.map(|domains| domains.to_vec());
        let reported_list: Option<Vec<&str>> = monitor["DomainList"]
            .as_array()
            .map(|domains| domains.iter().filter_map(Value::as_str).collect());
        assert_eq!(
            reported_list, declared_list,
            "case {case:?}: expected the declared DomainList, got {read}"
        );
        let declared_configuration = (row.configuration)();
        // The rate is a `double` in RUM's model, so a template's whole number and the
        // service's answer are the same NUMBER written two ways: compared as the value it is.
        if let Some(expected) = declared_configuration
            .get("SessionSampleRate")
            .and_then(Value::as_f64)
        {
            let reported = monitor["AppMonitorConfiguration"]["SessionSampleRate"].as_f64();
            assert_eq!(
                reported,
                Some(expected),
                "case {case:?}: expected the declared SessionSampleRate, got {read}"
            );
        }
        for member in ["AllowCookies", "Telemetries"] {
            if let Some(expected) = declared_configuration.get(member) {
                assert_eq!(
                    &monitor["AppMonitorConfiguration"][member],
                    expected,
                    "case {case:?}: expected the declared {member}, got {read}"
                );
            }
        }
        assert_eq!(
            monitor["DataStorage"]["CwLog"]["CwLogEnabled"].as_bool(),
            Some(row.cw_log_enabled),
            "case {case:?}: expected the declared CwLogEnabled, got {read}"
        );

        // The tag read a client makes of the deployed monitor reports the tags the stack gave
        // it: the declaration's own, and the stack-level set CloudFormation propagates.
        let mut expected_tags: BTreeMap<String, String> = row
            .tags
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();
        if row.stack_tags {
            expected_tags.insert(STACK_TAG.0.to_string(), STACK_TAG.1.to_string());
        }
        let held = listed_tags(
            &router,
            row.region,
            case,
            &monitor_arn(row.region, &name),
        )
        .await;
        assert_eq!(
            held, expected_tags,
            "case {case:?}: expected the deployed monitor to carry the stack's tags"
        );

        // And the DATA PLANE accepts telemetry for the id the stack published, which is what
        // a web client configured from the stack's outputs sends.
        let (status, answered) = rum(
            &router,
            row.region,
            "POST",
            &format!("/appmonitors/{published_id}/"),
            Some(rum_events_body(&published_id)),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected PutRumEvents for the published id to be accepted, got \
             {status} with body {answered}"
        );

        // The monitor lives in the Region the stack was deployed in alone: an app monitor is a
        // regional resource, so no other Region's read resolves the name.
        let elsewhere = if row.region == "us-east-1" {
            "eu-central-1"
        } else {
            "us-east-1"
        };
        let (status, read) = get_app_monitor(&router, elsewhere, &name).await;
        assert_eq!(
            (status, error_code(&read).as_str()),
            (404, NOT_FOUND),
            "case {case:?}: expected no monitor in {elsewhere}, got {status} with body {read}"
        );
    }
}

#[tokio::test]
async fn a_re_declared_property_reaches_the_app_monitor_rum_holds() {
    let (router, engine) = build_router_and_engine();
    let region = "us-west-2";
    let name = "sim-rum-cfn-updated";
    let stack_name = "rum-monitor-updated";
    let row = Row {
        case: "the first deployment",
        region,
        name: Some(name),
        domain: Some("before.example.com"),
        domain_list: None,
        cw_log_enabled: false,
        configuration: full_sampling,
        tags: &[],
        stack_tags: false,
        template: json_template,
    };
    let described = create_and_settle(
        &router,
        &engine,
        &Submission {
            case: row.case,
            region,
            stack_name,
            template: &json_template(&row, stack_name),
            stack_tags: false,
            settles: 1,
        },
    )
    .await;
    assert_eq!(
        opt_element(&described, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case \"the first deployment\": expected the create to complete, got {described}"
    );
    let (_, read) = get_app_monitor(&router, region, name).await;
    let minted = read["AppMonitor"]["Id"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    // The rows differ along what the re-declaration changes: the domain authority, and a
    // member of the configuration.
    let rows: [(&str, &str, f64); 2] = [
        ("another domain authority", "after.example.com", 1.0),
        ("a changed sampling rate", "after.example.com", 0.25),
    ];
    for (case, domain, rate) in rows {
        let revision = Row {
            case,
            region,
            name: Some(name),
            domain: Some(domain),
            domain_list: None,
            cw_log_enabled: false,
            configuration: full_sampling,
            tags: &[],
            stack_tags: false,
            template: json_template,
        };
        let mut template: Value = serde_json::from_str(&json_template(&revision, stack_name))
            .expect("the template is JSON");
        template["Resources"][MONITOR_LOGICAL_ID]["Properties"]["AppMonitorConfiguration"] =
            json!({"AllowCookies": true, "SessionSampleRate": rate});
        let (status, body) = cloudformation(
            &router,
            region,
            "UpdateStack",
            &[
                ("StackName", stack_name),
                ("TemplateBody", &template.to_string()),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from UpdateStack, got {status} with body {body}"
        );
        settle_the_stacks(&router, &engine, case).await;

        let (_, described) =
            cloudformation(&router, region, "DescribeStacks", &[("StackName", stack_name)]).await;
        assert_eq!(
            opt_element(&described, "StackStatus").as_deref(),
            Some("UPDATE_COMPLETE"),
            "case {case:?}: expected the update to complete, got {described}"
        );

        // The change reached the monitor THAT service holds, in place: the monitor keeps the
        // identity its create minted.
        let (status, read) = get_app_monitor(&router, region, name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected RUM to still serve the monitor, got {status} with body {read}"
        );
        let monitor = &read["AppMonitor"];
        assert_eq!(
            (
                monitor["Domain"].as_str(),
                monitor["AppMonitorConfiguration"]["SessionSampleRate"].as_f64(),
                monitor["Id"].as_str(),
            ),
            (Some(domain), Some(rate), Some(minted.as_str())),
            "case {case:?}: expected the re-declared properties on the monitor that exists, got \
             {read}"
        );
    }
}

#[tokio::test]
async fn deleting_the_stack_deletes_the_app_monitor_it_created() {
    let (router, engine) = build_router_and_engine();
    let region = "us-east-1";
    let case = "two monitors deleted with their stack";
    let stack_name = "rum-monitor-deleted";
    let names = ["rum-cfn-first", "rum-cfn-second"];
    let template = json!({
        "Resources": {
            "First": {
                "Type": RUM_APP_MONITOR,
                "Properties": {
                    "Name": names[0],
                    "Domain": "first.example.com",
                    "CwLogEnabled": false,
                },
            },
            "Second": {
                "Type": RUM_APP_MONITOR,
                "Properties": {
                    "Name": names[1],
                    "Domain": "second.example.com",
                    "CwLogEnabled": false,
                },
            },
        },
        "Outputs": {
            "FirstRef": {"Value": {"Ref": "First"}},
            "SecondId": {"Value": {"Fn::GetAtt": ["Second", "Id"]}},
        },
    })
    .to_string();

    let described = create_and_settle(
        &router,
        &engine,
        &Submission {
            case,
            region,
            stack_name,
            template: &template,
            stack_tags: false,
            settles: 1,
        },
    )
    .await;
    assert_eq!(
        opt_element(&described, "StackStatus").as_deref(),
        Some("CREATE_COMPLETE"),
        "case {case:?}: expected the create to complete, got {described}"
    );
    for name in names {
        let (status, read) = get_app_monitor(&router, region, name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected RUM to hold {name}, got {status} with body {read}"
        );
    }

    let (status, body) =
        cloudformation(&router, region, "DeleteStack", &[("StackName", stack_name)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {body}"
    );
    settle_the_stacks(&router, &engine, case).await;

    for name in names {
        let (status, read) = get_app_monitor(&router, region, name).await;
        assert_eq!(
            (status, error_code(&read).as_str()),
            (404, NOT_FOUND),
            "case {case:?}: expected {name} to be gone from RUM, got {status} with body {read}"
        );
    }
}

/// One refusal row: a declaration CloudWatch RUM will not take, and what the failed resource
/// must report for it.
struct Refused {
    case: &'static str,
    /// The name the declaration states, which no monitor may be left behind under.
    name: &'static str,
    /// The properties the declaration carries beside that name.
    properties: fn(&'static str) -> Value,
    /// Text the resource's failure reason has to carry: the owning service's own account of
    /// why it refused the call.
    states: &'static str,
}

fn refusals() -> Vec<Refused> {
    vec![
        // A domain authority outside the pattern RUM models is that service's own refusal, on
        // the member it names.
        Refused {
            case: "a Domain outside the pattern RUM models",
            name: "rum-cfn-bad-domain",
            properties: |name| {
                json!({"Name": name, "Domain": "ex..ample.com", "CwLogEnabled": false})
            },
            states: "at 'domain' failed to satisfy constraint",
        },
        // Naming BOTH forms of domain authority is the prose rule that service states for the
        // pair, so the refusal is its own sentence rather than a constraint clause.
        Refused {
            case: "a declaration naming both Domain and DomainList",
            name: "rum-cfn-both-domains",
            properties: |name| {
                json!({
                    "Name": name,
                    "Domain": "example.com",
                    "DomainList": ["example.com"],
                    "CwLogEnabled": false,
                })
            },
            states: "domain",
        },
        // And a property no call of this provider applies is refused by the provider itself,
        // naming it, rather than reported as a monitor created with less than the declaration
        // asked for.
        Refused {
            case: "a configuration member no call applies",
            name: "rum-cfn-unapplied",
            properties: |name| {
                json!({
                    "Name": name,
                    "Domain": "example.com",
                    "AppMonitorConfiguration": {
                        "MetricDestinations": [{"Destination": "CloudWatch"}],
                    },
                })
            },
            states: "MetricDestinations",
        },
    ]
}

#[tokio::test]
async fn a_declaration_rum_refuses_rolls_the_stack_back() {
    let region = "us-west-2";
    for (index, row) in refusals().into_iter().enumerate() {
        let (router, engine) = build_router_and_engine();
        let case = row.case;
        let stack_name = format!("rum-monitor-refusal-{index}");
        let template = json!({
            "Resources": {
                MONITOR_LOGICAL_ID: {
                    "Type": RUM_APP_MONITOR,
                    "Properties": (row.properties)(row.name),
                },
            },
            "Outputs": {REF_OUTPUT: {"Value": {"Ref": MONITOR_LOGICAL_ID}}},
        })
        .to_string();

        // The create fails, so the stack owes its own conclusion and then the rollback that
        // conclusion makes due: two transitions on the stack's own clock.
        let described = create_and_settle(
            &router,
            &engine,
            &Submission {
                case,
                region,
                stack_name: &stack_name,
                template: &template,
                stack_tags: false,
                settles: 2,
            },
        )
        .await;
        assert_eq!(
            opt_element(&described, "StackStatus").as_deref(),
            Some("ROLLBACK_COMPLETE"),
            "case {case:?}: expected the failed create to be rolled back rather than publish a \
             monitor RUM never created, got {described}"
        );

        // The failure is reported on the resource that failed, with the account of why —
        // never the template-format error a type CloudFormation does not know is refused
        // with.
        let (_, events) = cloudformation(
            &router,
            region,
            "DescribeStackEvents",
            &[("StackName", &stack_name)],
        )
        .await;
        assert!(
            !events.contains(UNRECOGNIZED_TYPES),
            "case {case:?}: expected no template-format error for a type AWS publishes, got \
             {events}"
        );
        let reasons = elements(&events, "ResourceStatusReason");
        assert!(
            reasons.iter().any(|reason| reason.contains(row.states)),
            "case {case:?}: expected a failure reason carrying {:?}, got {reasons:?}",
            row.states
        );

        // And nothing was created: RUM holds no monitor under the declared name.
        let (status, read) = get_app_monitor(&router, region, row.name).await;
        assert_eq!(
            (status, error_code(&read).as_str()),
            (404, NOT_FOUND),
            "case {case:?}: expected no monitor under {:?}, got {status} with body {read}",
            row.name
        );
    }
}
