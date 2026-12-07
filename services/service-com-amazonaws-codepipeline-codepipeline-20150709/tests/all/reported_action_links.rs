// SPDX-License-Identifier: CC0-1.0

//! WHERE the deep link an action's state carries is announced, and WHICH resource it names.
//!
//! The rule under test: `ActionState$entityUrl` is a link the CALLER FOLLOWS, so it is
//! announced on the `host[:port]` the reading request reached this emulator at — the only
//! address a client of this emulator resolves — while the resource it names (its path,
//! query and fragment) is the action type's published `entityUrlTemplate` with every
//! `{Config:<property>}` reference replaced by the action's configuration value for that
//! property. An action type publishing no template reports no link at all.
//!
//! The rows span what the rule generalises over: the action type (a source, an invoke, a
//! deploy, an approval gate that publishes no template, a partner integration whose
//! template names the partner's own host, and ones the CALLER registered, whose template
//! names its system in each of the three forms a URL reference can — a scheme and a host,
//! a host alone, and neither), the configuration values its references resolve to, the
//! Region the state is read in, and the endpoint the reading request addressed (an address
//! with a port, a loopback name, a bracketed IPv6 literal, an in-process caller on a
//! served emulator, and an emulator served on no port at all).
//!
//! Every assertion goes through the router, and every template is read back out of
//! `ListActionTypes` rather than written out here: what is asserted is that the state
//! announces the PUBLISHED template's resource on this emulator, not that the link equals
//! one particular string.

use serde_json::{json, Value};

use crate::pipeline_lifecycle::{build_stage, source_stage, Emulator, ROLE_ARN};

/// The scheme every address this emulator announces is reached over.
const ANNOUNCED_SCHEME: &str = "https://";

/// What a URL reference names BELOW its authority: its path, query and fragment, with the
/// authority (`scheme://host`, or a bare `//host`) dropped when it carries one and a
/// `://` that appears only after the path has begun left alone.
///
/// A reference naming no authority at all is a path already, and is reported from the root
/// of the announcing emulator.
pub(crate) fn announced_resource(url: &str) -> String {
    let after_authority = |rest: &str| match rest.find(['/', '?', '#']) {
        Some(at) => rest[at..].to_string(),
        None => String::new(),
    };
    let resource = match url.split_once("://") {
        Some((scheme, rest)) if !scheme.is_empty() && !scheme.contains(['/', '?', '#']) => {
            after_authority(rest)
        }
        _ => match url.strip_prefix("//") {
            Some(rest) => after_authority(rest),
            None => url.to_string(),
        },
    };
    if resource.is_empty() || resource.starts_with('/') {
        resource
    } else {
        format!("/{resource}")
    }
}

/// One row of the table.
struct Row {
    case: &'static str,
    /// The base URL the emulator publishes, when it is served on a port.
    base: Option<&'static str>,
    /// The endpoint the reading request addressed.
    host: Option<&'static str>,
    /// The `host[:port]` every link this row's read reports must be announced on.
    announced: &'static str,
    /// The Region every call of the row is signed for.
    region: &'static str,
    /// The `ActionTypeId` of the action under test, and the owner filter the listing
    /// reports it under.
    category: &'static str,
    owner: &'static str,
    provider: &'static str,
    /// The action's own configuration — what the template's references resolve to.
    configuration: Value,
    /// Whether the action takes the source stage's artifact (its action type's
    /// `inputArtifactDetails` minimum).
    input_artifact: bool,
    /// The `entityUrlTemplate` to REGISTER the action type with, for a row whose owner is
    /// `Custom` — the template text is the caller's, so the forms a `UrlTemplate` may take
    /// are a row's to vary. `None` for an action type the service publishes itself.
    registered_template: Option<&'static str>,
    /// The resource the reported link must name, written out rather than derived, for a
    /// row whose template this suite states itself. `None` for a row whose template comes
    /// out of the catalog, where the resource is read off the published template.
    expected_resource: Option<&'static str>,
}

/// The host an emulator served on no port at all announces: the base the framework reports
/// for it (`smithy_server_runtime::UNSERVED_URL_BASE`), a name RFC 6761 reserves so that
/// nothing resolves it — the truth about an emulator serving no port, rather than a name of
/// AWS's.
fn unserved_authority() -> &'static str {
    smithy_server_runtime::UNSERVED_URL_BASE
        .split_once("://")
        .map_or(smithy_server_runtime::UNSERVED_URL_BASE, |(_, authority)| authority)
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a CodeCommit source read on the loopback data port",
            base: None,
            host: Some("127.0.0.1:37915"),
            announced: "127.0.0.1:37915",
            region: "us-west-2",
            category: "Source",
            owner: "AWS",
            provider: "CodeCommit",
            configuration: json!({"RepositoryName": "etl-repo", "BranchName": "main"}),
            input_artifact: false,
            registered_template: None,
            expected_resource: None,
        },
        Row {
            case: "a Lambda invoke read through a loopback name",
            base: None,
            host: Some("localhost:9297"),
            announced: "localhost:9297",
            region: "us-east-1",
            category: "Invoke",
            owner: "AWS",
            provider: "Lambda",
            configuration: json!({"FunctionName": "transform", "UserParameters": "{}"}),
            input_artifact: false,
            registered_template: None,
            expected_resource: None,
        },
        // An action type the issue this suite was written for did not cite, whose template
        // carries its reference in a path segment and the Region in the query.
        Row {
            case: "an S3 deploy read over an IPv6 loopback",
            base: None,
            host: Some("[::1]:9297"),
            announced: "[::1]:9297",
            region: "eu-west-2",
            category: "Deploy",
            owner: "AWS",
            provider: "S3",
            configuration: json!({
                "BucketName": "deploy-target",
                "Extract": "true",
                "ObjectKey": "app/release.zip",
            }),
            input_artifact: true,
            registered_template: None,
            expected_resource: None,
        },
        Row {
            case: "a Step Functions invoke on an emulator served at its data port",
            base: Some("https://127.0.0.1:9443"),
            host: None,
            announced: "127.0.0.1:9443",
            region: "ap-southeast-1",
            category: "Invoke",
            owner: "AWS",
            provider: "StepFunctions",
            configuration: json!({
                "StateMachineArn": "arn:aws:states:ap-southeast-1:000000000000:stateMachine:etl",
            }),
            input_artifact: false,
            registered_template: None,
            expected_resource: None,
        },
        // A partner integration, whose published template names the PARTNER's own host:
        // the same rule, one host further out — the resource is the partner's page, the
        // address it is announced on is this emulator's.
        Row {
            case: "a GitHub source action, whose template names the partner's host",
            base: None,
            host: Some("127.0.0.1:37915"),
            announced: "127.0.0.1:37915",
            region: "us-east-2",
            category: "Source",
            owner: "ThirdParty",
            provider: "GitHub",
            configuration: json!({
                "Owner": "an-org",
                "Repo": "etl",
                "Branch": "release",
                "OAuthToken": "token",
            }),
            input_artifact: false,
            registered_template: None,
            expected_resource: None,
        },
        Row {
            case: "an approval gate, whose action type publishes no template",
            base: None,
            host: Some("127.0.0.1:41001"),
            announced: "127.0.0.1:41001",
            region: "us-east-1",
            category: "Approval",
            owner: "AWS",
            provider: "Manual",
            configuration: json!({"CustomData": "ship it"}),
            input_artifact: false,
            registered_template: None,
            expected_resource: None,
        },
        // The three forms a registered `UrlTemplate` can name its system in: a scheme and
        // an authority, an authority alone, and a reference with neither. Each names its
        // own resource, and each is announced on this emulator.
        Row {
            case: "a registered template naming a scheme and a host, served on no port",
            base: None,
            host: None,
            announced: "",
            region: "us-east-2",
            category: "Test",
            owner: "Custom",
            provider: "Nightly-Suite_1",
            configuration: json!({"JobName": "nightly"}),
            input_artifact: false,
            registered_template: Some("https://ci.example.test/jobs/{Config:JobName}/runs"),
            expected_resource: Some("/jobs/nightly/runs"),
        },
        Row {
            case: "a registered template naming a host and no scheme",
            base: None,
            host: Some("127.0.0.1:37915"),
            announced: "127.0.0.1:37915",
            region: "us-east-2",
            category: "Test",
            owner: "Custom",
            provider: "Nightly-Suite_2",
            configuration: json!({"JobName": "weekly"}),
            input_artifact: false,
            registered_template: Some("//ci.example.test/jobs/{Config:JobName}/runs"),
            expected_resource: Some("/jobs/weekly/runs"),
        },
        Row {
            case: "a registered template naming a path and no host at all",
            base: None,
            host: Some("localhost:9297"),
            announced: "localhost:9297",
            region: "us-east-2",
            category: "Test",
            owner: "Custom",
            provider: "Nightly-Suite_3",
            configuration: json!({"JobName": "hourly"}),
            input_artifact: false,
            registered_template: Some("jobs/{Config:JobName}/runs"),
            expected_resource: Some("/jobs/hourly/runs"),
        },
        // A reference whose QUERY carries a `://` of its own, which no part of the rule
        // reads as a host: everything from the path on is the resource it names.
        Row {
            case: "a registered template carrying a scheme separator inside its query",
            base: None,
            host: Some("127.0.0.1:41001"),
            announced: "127.0.0.1:41001",
            region: "us-east-2",
            category: "Test",
            owner: "Custom",
            provider: "Nightly-Suite_4",
            configuration: json!({"JobName": "nightly-2"}),
            input_artifact: false,
            registered_template: Some("jobs/{Config:JobName}?callback=custom://run"),
            expected_resource: Some("/jobs/nightly-2?callback=custom://run"),
        },
    ]
}

/// The `host[:port]` the row's read is announced on: the address it addressed, and the
/// unserved base for the row that addressed none on an emulator served nowhere.
fn announced_of(row: &Row) -> &str {
    if row.announced.is_empty() {
        unserved_authority()
    } else {
        row.announced
    }
}

/// The action under test, as a declared action of its own stage.
fn action_of(row: &Row) -> Value {
    let mut action = json!({
        "name": "Subject",
        "actionTypeId": {
            "category": row.category,
            "owner": row.owner,
            "provider": row.provider,
            "version": "1",
        },
        "configuration": row.configuration,
    });
    if row.input_artifact {
        action["inputArtifacts"] = json!([{"name": "SourceOut"}]);
    }
    if row.category == "Source" {
        action["outputArtifacts"] = json!([{"name": "SourceOut"}]);
    }
    action
}

/// The declaration the row's action is read out of, and the stage the state reports it
/// under: a source action is the pipeline's own source stage, and any other action acts on
/// what a source stage before it fetched (`state::validate_declaration` holds a
/// declaration to both).
fn declaration_of(row: &Row, name: &str) -> (Value, usize) {
    let (stages, stage_index) = if row.category == "Source" {
        (
            vec![
                json!({"name": "Source", "actions": [action_of(row)]}),
                build_stage("Build", 1),
            ],
            0,
        )
    } else {
        (
            vec![
                source_stage("Source"),
                json!({"name": "Subject", "actions": [action_of(row)]}),
            ],
            1,
        )
    };
    (
        json!({
            "name": name,
            "roleArn": ROLE_ARN,
            "artifactStore": {"type": "S3", "location": "my-bucket"},
            "stages": stages,
        }),
        stage_index,
    )
}

/// `template` as a link a caller FOLLOWS: the two placeholders a published template
/// carries for the console it opens in (`{Console}`) and the Region that console is read
/// in (`{Region}`) resolved for this read — the console being this emulator, the only one
/// a client of this deployment reaches — and every `{Config:<property>}` reference
/// replaced by `configuration`'s value for that property.
fn resolved(template: &str, configuration: &Value, region: &str, origin: &str) -> String {
    let mut link = template
        .replace("{Console}", origin)
        .replace("{Region}", region);
    for (property, value) in configuration.as_object().into_iter().flatten() {
        let value = value.as_str().unwrap_or_default();
        link = link.replace(&format!("{{Config:{property}}}"), value);
    }
    link
}

/// The `entityUrlTemplate` the listing publishes for one action type in `region`, or
/// `None` when that action type publishes none.
async fn published_template(emulator: &Emulator, row: &Row) -> Option<String> {
    let catalog = emulator
        .ok_addressed(
            row.region,
            row.host,
            "ListActionTypes",
            &json!({"actionOwnerFilter": row.owner}),
        )
        .await;
    catalog["actionTypes"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| {
            entry["id"]["category"] == json!(row.category)
                && entry["id"]["provider"] == json!(row.provider)
        })
        .unwrap_or_else(|| {
            panic!(
                "case {:?}: the listing publishes the action type under test, got {catalog}",
                row.case
            )
        })["settings"]["entityUrlTemplate"]
        .as_str()
        .map(str::to_string)
}

/// Register the row's action type when the CALLER owns it, with the template the row
/// names.
async fn register_if_custom(emulator: &Emulator, row: &Row) {
    let Some(template) = row.registered_template else {
        return;
    };
    emulator
        .ok_addressed(
            row.region,
            row.host,
            "CreateCustomActionType",
            &json!({
                "category": row.category,
                "provider": row.provider,
                "version": "1",
                "settings": {
                    "entityUrlTemplate": template,
                },
                "configurationProperties": [{
                    "name": "JobName",
                    "required": true,
                    "key": true,
                    "secret": false,
                    "queryable": false,
                }],
                "inputArtifactDetails": {"minimumCount": 0, "maximumCount": 1},
                "outputArtifactDetails": {"minimumCount": 0, "maximumCount": 1},
            }),
        )
        .await;
}

#[tokio::test]
async fn an_action_state_announces_its_action_types_page_on_this_emulator() {
    for (index, row) in rows().into_iter().enumerate() {
        let emulator = Emulator::served_at(row.base);
        register_if_custom(&emulator, &row).await;

        let pipeline = format!("linked-{index}");
        let (declaration, stage_index) = declaration_of(&row, &pipeline);
        emulator
            .ok_addressed(
                row.region,
                row.host,
                "CreatePipeline",
                &json!({"pipeline": declaration}),
            )
            .await;

        let template = published_template(&emulator, &row).await;
        let state = emulator
            .ok_addressed(
                row.region,
                row.host,
                "GetPipelineState",
                &json!({"name": pipeline}),
            )
            .await;
        let action = &state["stageStates"][stage_index]["actionStates"][0];
        let reported = action.get("entityUrl").and_then(Value::as_str);

        let Some(template) = template else {
            assert_eq!(
                reported, None,
                "case {:?}: the action type publishes no template, so the state reports no \
                 link, got {action}",
                row.case
            );
            continue;
        };

        let origin = format!("{ANNOUNCED_SCHEME}{}", announced_of(&row));
        let resource = resolved(&template, &row.configuration, row.region, &origin);
        assert!(
            !resource.contains("{Config:"),
            "case {:?}: every reference of the published template is resolved by the \
             action's configuration, got {resource:?}",
            row.case
        );
        // A row that states its own template states the resource too, written out, so the
        // split this suite asserts is not the one the implementation makes.
        let resource = row
            .expected_resource
            .map_or_else(|| announced_resource(&resource), str::to_string);
        let expected = format!("{ANNOUNCED_SCHEME}{}{resource}", announced_of(&row));        assert_eq!(
            reported,
            Some(expected.as_str()),
            "case {:?}: expected the published template's resource announced on this \
             emulator ({expected:?}), got {reported:?}",
            row.case
        );
    }
}

/// RULE, read as the invariant it exists for: a link the state reports is an address of
/// THIS emulator — it never announces the host a published template names, because no
/// component of this deployment serves that host.
#[tokio::test]
async fn no_reported_link_announces_the_host_its_template_names() {
    for (index, row) in rows().into_iter().enumerate() {
        let emulator = Emulator::served_at(row.base);
        register_if_custom(&emulator, &row).await;

        let pipeline = format!("announced-{index}");
        let (declaration, stage_index) = declaration_of(&row, &pipeline);
        emulator
            .ok_addressed(
                row.region,
                row.host,
                "CreatePipeline",
                &json!({"pipeline": declaration}),
            )
            .await;
        let state = emulator
            .ok_addressed(
                row.region,
                row.host,
                "GetPipelineState",
                &json!({"name": pipeline}),
            )
            .await;
        let Some(reported) = state["stageStates"][stage_index]["actionStates"][0]
            .get("entityUrl")
            .and_then(Value::as_str)
        else {
            continue;
        };
        let origin = format!("{ANNOUNCED_SCHEME}{}", announced_of(&row));
        assert!(
            reported.starts_with(&origin),
            "case {:?}: a link the caller follows is announced on {origin:?}, got \
             {reported:?}",
            row.case
        );
        // The hosts the published templates of this table name — each the console or the
        // site of the system the action acts on, none of them served here.
        for external in [
            "console.aws.amazon.com",
            "github.com",
            "app.ghostinspector.com",
            "ci.example.test",
        ] {
            assert!(
                !reported.starts_with(&format!("{ANNOUNCED_SCHEME}{external}")),
                "case {:?}: {external} is not an address this emulator serves, got \
                 {reported:?}",
                row.case
            );
        }
    }
}

/// RULE (the same rule as an invariant over the READER): one stored action names the same
/// resource wherever it is read, announced each time on the endpoint that read reached this
/// emulator at — so a caller that follows the link reaches the emulator it is talking to.
#[tokio::test]
async fn one_stored_action_is_announced_on_each_endpoint_it_is_read_at() {
    // The endpoints the same pipeline is read at: an address with a port, two other host
    // forms, and an in-process caller that addressed none.
    let endpoints: [Option<&str>; 4] = [
        Some("127.0.0.1:37915"),
        Some("localhost:9297"),
        Some("[::1]:9297"),
        None,
    ];
    let emulator = Emulator::served_at(None);
    let row = Row {
        case: "one pipeline read at several endpoints",
        base: None,
        host: None,
        announced: "",
        region: "us-west-2",
        category: "Deploy",
        owner: "AWS",
        provider: "S3",
        configuration: json!({"BucketName": "deploy-target", "Extract": "true"}),
        input_artifact: true,
        registered_template: None,
        expected_resource: None,
    };
    let (declaration, stage_index) = declaration_of(&row, "read-anywhere");
    emulator
        .ok_addressed(
            row.region,
            None,
            "CreatePipeline",
            &json!({"pipeline": declaration}),
        )
        .await;
    let template = published_template(&emulator, &row)
        .await
        .unwrap_or_else(|| panic!("the S3 deploy action type publishes a template"));

    for host in endpoints {
        let state = emulator
            .ok_addressed(
                row.region,
                host,
                "GetPipelineState",
                &json!({"name": "read-anywhere"}),
            )
            .await;
        let reported = state["stageStates"][stage_index]["actionStates"][0]["entityUrl"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let authority = host.unwrap_or_else(unserved_authority);
        let origin = format!("{ANNOUNCED_SCHEME}{authority}");
        // The resource the published template names for this action, read for the endpoint
        // this read arrived at: the console placeholder resolves to the console this
        // deployment serves, which is the emulator the read reached.
        let resource = announced_resource(&resolved(
            &template,
            &row.configuration,
            row.region,
            &origin,
        ));
        let expected = format!("{ANNOUNCED_SCHEME}{authority}{resource}");
        assert_eq!(
            reported, expected,
            "case {host:?}: expected the stored action's resource announced on the \
             endpoint the read arrived at ({expected:?}), got {reported:?}"
        );
    }
}

/// RULE, read in the other direction: the Region the state is read FOR is the Region whose
/// console page the template lays out, so one stored action read in two Regions names that
/// Region's page — the Region is the published template's own `{Region}` placeholder,
/// resolved for the read, and the announced address is the reader's.
#[tokio::test]
async fn the_region_the_state_is_read_for_is_the_one_the_link_names() {
    let emulator = Emulator::served_at(None);
    /// The row under test, read for `region`.
    fn lambda_in(region: &'static str) -> Row {
        Row {
            case: "one pipeline read for two Regions",
            base: None,
            host: None,
            announced: "",
            region,
            category: "Invoke",
            owner: "AWS",
            provider: "Lambda",
            configuration: json!({"FunctionName": "transform"}),
            input_artifact: false,
            registered_template: None,
            expected_resource: None,
        }
    }

    for region in ["us-west-2", "eu-central-1"] {
        let in_region = lambda_in(region);
        let pipeline = format!("regional-{region}");
        let (declaration, stage_index) = declaration_of(&in_region, &pipeline);
        emulator
            .ok_addressed(
                region,
                None,
                "CreatePipeline",
                &json!({"pipeline": declaration}),
            )
            .await;
        let template = published_template(&emulator, &in_region)
            .await
            .unwrap_or_else(|| panic!("case {region:?}: the Lambda action type publishes a template"));
        let origin = format!("{ANNOUNCED_SCHEME}{}", unserved_authority());
        let resource = announced_resource(&resolved(
            &template,
            &in_region.configuration,
            region,
            &origin,
        ));
        assert!(
            resource.contains(region),
            "case {region:?}: the published template names the Region with the placeholder \
             a read resolves, got {resource:?}"
        );
        let state = emulator
            .ok_addressed(
                region,
                None,
                "GetPipelineState",
                &json!({"name": pipeline}),
            )
            .await;
        let reported = state["stageStates"][stage_index]["actionStates"][0]["entityUrl"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let expected = format!("{ANNOUNCED_SCHEME}{}{resource}", unserved_authority());        assert_eq!(
            reported, expected,
            "case {region:?}: expected the page the Region's own template lays out, \
             announced on this emulator ({expected:?}), got {reported:?}"
        );
    }
}
