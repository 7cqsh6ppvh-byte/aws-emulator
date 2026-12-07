// SPDX-License-Identifier: CC0-1.0

//! The `ActionTypeSettings` TEXT the action-type catalog the service publishes reports,
//! over the wire the service actually speaks (`awsJson1_1`, `POST /` with
//! `X-Amz-Target: CodePipeline_20150709.ListActionTypes`).
//!
//! The rule under test: every `ActionTypeSettings` member of an action type the SERVICE
//! publishes is a TEMPLATE a console resolves — `entityUrlTemplate` is "[t]he URL returned
//! to the CodePipeline console that provides a deep link to the resources of the external
//! system" and `CreateCustomActionTypeInput$configurationProperties` documents the
//! `{Config:name}` reference a template names an action's configuration with
//! (`smithy_query query="shape" shape="ActionTypeSettings"`). So the catalog reports the
//! template TEXT with every substitution point still in it — the console a deep link opens
//! in (`{Console}`), the Region that console is read in (`{Region}`), the action's
//! configuration (`{Config:<property>}`), the external system's run
//! (`{ExternalExecutionId}`) and the revision the action consumed (`{RevisionId}`) — and
//! publishes exactly the members its provider publishes, no more. Nothing about the CALL
//! is written into that text, so the catalog reads the same for every reader.
//!
//! The one end that RESOLVES such a template is the other one: `ActionState$entityUrl`, a
//! link a caller follows, where the console placeholder resolves to the console this
//! deployment serves (the emulator the read arrived at), the Region placeholder to the
//! Region the state is read for, and each configuration reference to the value the
//! action's own configuration gives it.
//!
//! The rows span what the rule generalises over: the category, the owner, how many
//! `settings` members the provider publishes and which, whether the template names a
//! console at all, whether it names the Region in a query or in a fragment, how many
//! configuration references it carries, and the entries that publish a placeholder no
//! other entry does (`{ExternalExecutionId}`, `{RevisionId}`). Every assertion goes
//! through the router.

use serde_json::{json, Value};

use service_com_amazonaws_codepipeline_codepipeline_20150709::state::{
    BUILT_IN_ACTION_TYPES, CATALOG_CONSOLE_PLACEHOLDER, CATALOG_REGION_PLACEHOLDER,
};

use crate::pipeline_lifecycle::{build_stage, source_stage, Emulator, ROLE_ARN};

/// The console host a published template must NOT name: the catalog publishes the
/// placeholder a console resolves, so no console of its own appears in the text.
const CONSOLE_HOST: &str = "console.aws.amazon.com";

/// An `ActionTypeId` as a row writes it.
type Id = (&'static str, &'static str, &'static str, &'static str);

/// Every action type the listing reports for `body`, read signed for `region`.
async fn listed(emulator: &Emulator, region: &str, body: &Value) -> Vec<Value> {
    let answer = emulator
        .ok_addressed(region, None, "ListActionTypes", body)
        .await;
    assert_eq!(
        answer.get("nextToken"),
        None,
        "the published catalog fits one page, got {answer}"
    );
    answer["actionTypes"]
        .as_array()
        .unwrap_or_else(|| panic!("actionTypes is a list, got {answer}"))
        .clone()
}

/// The one entry the listing reports for `id`, read signed for `region`.
async fn entry(emulator: &Emulator, region: &str, body: &Value, id: Id) -> Value {
    let all = listed(emulator, region, body).await;
    let found: Vec<&Value> = all
        .iter()
        .filter(|entry| {
            entry["id"]["category"] == json!(id.0)
                && entry["id"]["owner"] == json!(id.1)
                && entry["id"]["provider"] == json!(id.2)
                && entry["id"]["version"] == json!(id.3)
        })
        .collect();
    assert_eq!(
        found.len(),
        1,
        "case {id:?}: the catalog reports this action type exactly once, got {all:?}"
    );
    found[0].clone()
}

/// One row of [`published_templates`]: a published action type and the whole `settings`
/// structure the catalog must report for it.
struct Row {
    case: &'static str,
    id: Id,
    settings: Value,
}

/// The `settings` of a SET of published action types.
///
/// Source: the catalog table in `state::built_in_catalog`, which records for each entry
/// where its text comes from — the entries whose detail the service's own catalog is
/// observed to publish carry that text verbatim.
fn published_templates() -> Vec<Row> {
    vec![
        Row {
            case: "a console page named by no configuration value, with the Region in a \
                   query and an empty fragment",
            id: ("Source", "AWS", "S3", "1"),
            settings: json!({"entityUrlTemplate": "{Console}/s3/home?region={Region}#"}),
        },
        Row {
            case: "two different console pages, each naming one configuration value, one \
                   of them inside a fragment",
            id: ("Invoke", "AWS", "Lambda", "1"),
            settings: json!({
                "entityUrlTemplate":
                    "{Console}/lambda/home?region={Region}#/functions/{Config:FunctionName}",
                "executionUrlTemplate":
                    "{Console}/cloudwatch/home?region={Region}\
                     #logStream:group=%252Faws%252Flambda%252F{Config:FunctionName}",
            }),
        },
        Row {
            case: "one console page published as both the resource page and the run page",
            id: ("Deploy", "AWS", "Lambda", "1"),
            settings: json!({
                "entityUrlTemplate":
                    "{Console}/lambda/home?region={Region}#/functions/{Config:FunctionName}",
                "executionUrlTemplate":
                    "{Console}/lambda/home?region={Region}#/functions/{Config:FunctionName}",
            }),
        },
        Row {
            case: "a console page naming two configuration values in its path",
            id: ("Deploy", "AWS", "CodeDeploy", "1"),
            settings: json!({
                "entityUrlTemplate":
                    "{Console}/codesuite/codedeploy/applications/{Config:ApplicationName}\
                     /deployment-groups/{Config:DeploymentGroupName}?region={Region}",
            }),
        },
        Row {
            case: "a partner's own pages, which name no console and no Region, and its \
                   sign-up page",
            id: ("Test", "ThirdParty", "GhostInspector", "1"),
            settings: json!({
                "entityUrlTemplate": "https://app.ghostinspector.com/tests/{Config:TestId}",
                "executionUrlTemplate":
                    "https://app.ghostinspector.com/results/{ExternalExecutionId}",
                "thirdPartyConfigurationUrl": "https://app.ghostinspector.com/code-pipeline",
            }),
        },
        Row {
            case: "a partner source integration, whose revision page names the revision \
                   the action consumed and which publishes no sign-up page",
            id: ("Source", "ThirdParty", "GitHub", "1"),
            settings: json!({
                "entityUrlTemplate":
                    "https://github.com/{Config:Owner}/{Config:Repo}/tree/{Config:Branch}",
                "revisionUrlTemplate":
                    "https://github.com/{Config:Owner}/{Config:Repo}/commit/{RevisionId}",
            }),
        },
        Row {
            case: "an action type whose provider publishes no page at all",
            id: ("Approval", "AWS", "Manual", "1"),
            settings: json!({}),
        },
    ]
}

/// RULE: each published action type reports exactly the `settings` members its provider
/// publishes, each as the template text — placeholders and all.
#[tokio::test]
async fn each_published_action_type_reports_its_providers_template_text() {
    let emulator = Emulator::new();
    for Row { case, id, settings } in published_templates() {
        let reported = entry(&emulator, "us-east-1", &json!({}), id).await;
        assert_eq!(
            reported["settings"], settings,
            "case {case:?} ({id:?}): expected exactly these settings, got {}",
            reported["settings"]
        );
    }
}

/// RULE, read as the invariant it exists for: a template carries no fact about the call
/// that read it, so the published catalog is the same text for every reader — whichever
/// Region a call is signed for, and whichever Region `regionFilter` asks about.
#[tokio::test]
async fn a_published_template_is_the_same_text_for_every_reader() {
    let emulator = Emulator::new();

    // (case, the Region the call is signed for, regionFilter). The Regions differ in
    // partition prefix and in length, and the last row asks about a Region other than the
    // caller's own.
    let readers: [(&str, &str, Option<&str>); 4] = [
        ("the caller's own Region", "us-east-1", None),
        ("another signing Region", "eu-central-1", None),
        (
            "a filter naming the caller's own Region",
            "ap-southeast-2",
            Some("ap-southeast-2"),
        ),
        (
            "a filter naming another Region",
            "us-east-1",
            Some("us-west-2"),
        ),
    ];

    let mut everywhere: Option<Vec<Value>> = None;
    for (case, signed_in, filter) in readers {
        let body = match filter {
            None => json!({}),
            Some(filter) => json!({"regionFilter": filter}),
        };
        for Row { case: row, id, settings } in published_templates() {
            let reported = entry(&emulator, signed_in, &body, id).await;
            assert_eq!(
                reported["settings"], settings,
                "case {case:?}/{row:?} ({id:?}): a published template is the provider's \
                 text, not this reader's, got {}",
                reported["settings"]
            );
        }

        let page = listed(&emulator, signed_in, &body).await;
        match &everywhere {
            None => everywhere = Some(page),
            Some(first) => assert_eq!(
                &page, first,
                "case {case:?}: the published catalog reads the same for every reader, got \
                 {page:?}"
            ),
        }
    }
}

/// RULE as an invariant over the WHOLE published catalog, so an entry added later cannot
/// break it: a published URL is either a page of the provider's own or a template opening
/// on the console placeholder, a template naming a console names the Region placeholder
/// with it, and no entry writes a console host of its own into the text.
#[tokio::test]
async fn no_published_template_names_a_console_host_of_its_own() {
    let emulator = Emulator::new();
    let region = "us-west-2";
    let page = listed(&emulator, region, &json!({})).await;
    assert_eq!(
        page.len(),
        BUILT_IN_ACTION_TYPES.len(),
        "the listing reports every published action type, got {page:?}"
    );

    let mut consoles = 0_usize;
    for entry in &page {
        let id = &entry["id"];
        let case = format!(
            "{}/{}/{}/{}",
            id["category"], id["owner"], id["provider"], id["version"]
        );
        let settings = entry["settings"]
            .as_object()
            .unwrap_or_else(|| panic!("case {case}: settings are a structure, got {entry}"));
        for (member, url) in settings {
            let url = url
                .as_str()
                .unwrap_or_else(|| panic!("case {case}: {member} is a string, got {entry}"));
            assert!(
                !url.contains(CONSOLE_HOST),
                "case {case}: {member} publishes {CATALOG_CONSOLE_PLACEHOLDER} rather than \
                 {CONSOLE_HOST}, got {url}"
            );
            assert!(
                !url.contains(region),
                "case {case}: {member} is a template, so the Region it was read for is not \
                 written into it, got {url}"
            );
            if let Some(rest) = url.strip_prefix(CATALOG_CONSOLE_PLACEHOLDER) {
                consoles += 1;
                assert!(
                    rest.starts_with('/'),
                    "case {case}: {member} names the console's own page below it, got {url}"
                );
                assert!(
                    url.contains(CATALOG_REGION_PLACEHOLDER),
                    "case {case}: {member} is a link into one Region's console, so it names \
                     {CATALOG_REGION_PLACEHOLDER}, got {url}"
                );
            } else {
                assert!(
                    url.starts_with("https://"),
                    "case {case}: {member} is the provider's own https page, got {url}"
                );
            }
        }
    }
    assert!(
        consoles > 0,
        "the catalog publishes console templates, so the placeholder branch above is \
         exercised, got {page:?}"
    );
}

/// One row of [`an_action_states_link_resolves_the_template_the_catalog_publishes`].
struct LinkRow {
    case: &'static str,
    /// The endpoint the reading request addressed, which the reported link is announced
    /// on and the console it names resolves to.
    host: &'static str,
    /// The Region every call of the row is signed for.
    region: &'static str,
    id: Id,
    /// The action's own configuration — what the template's references resolve to.
    configuration: Value,
}

/// The declaration the row's action is read out of, and the stage the state reports it
/// under: a source action is the pipeline's own source stage, and any other action acts on
/// what a source stage before it fetched.
fn declaration_of(row: &LinkRow, name: &str) -> (Value, usize) {
    let mut action = json!({
        "name": "Subject",
        "actionTypeId": {
            "category": row.id.0,
            "owner": row.id.1,
            "provider": row.id.2,
            "version": row.id.3,
        },
        "configuration": row.configuration.clone(),
    });
    let (stages, stage_index) = if row.id.0 == "Source" {
        action["outputArtifacts"] = json!([{"name": "SourceOut"}]);
        (
            vec![
                json!({"name": "Source", "actions": [action]}),
                build_stage("Build", 1),
            ],
            0,
        )
    } else {
        (
            vec![
                source_stage("Source"),
                json!({"name": "Subject", "actions": [action]}),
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

/// RULE at the other end of the template: the link an action's state reports is the
/// PUBLISHED template resolved for the read — the console placeholder the emulator the
/// read arrived at, the Region placeholder the Region read for, and each configuration
/// reference the action's own value.
///
/// The template is read back out of `ListActionTypes` rather than written out here, so
/// what is asserted is that one text is published and the other resolved from it.
#[tokio::test]
async fn an_action_states_link_resolves_the_template_the_catalog_publishes() {
    // The rows differ in the action type (an invoke, the deploy action this report added,
    // and a partner source action whose template names no console), the endpoint the read
    // arrives at and the Region it is signed for.
    let rows = [
        LinkRow {
            case: "an invoke action read on the data port",
            host: "127.0.0.1:37915",
            region: "us-west-2",
            id: ("Invoke", "AWS", "Lambda", "1"),
            configuration: json!({"FunctionName": "transform"}),
        },
        LinkRow {
            case: "a deploy action read through a loopback name",
            host: "localhost:9297",
            region: "eu-central-1",
            id: ("Deploy", "AWS", "Lambda", "1"),
            configuration: json!({"FunctionName": "release", "FunctionAlias": "live"}),
        },
        LinkRow {
            case: "a partner source action, whose template names the partner's own host",
            host: "[::1]:9297",
            region: "us-east-2",
            id: ("Source", "ThirdParty", "GitHub", "1"),
            configuration: json!({
                "Owner": "an-org",
                "Repo": "etl",
                "Branch": "release",
                "OAuthToken": "token",
            }),
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let emulator = Emulator::new();
        let pipeline = format!("resolved-{index}");
        let (declaration, stage_index) = declaration_of(row, &pipeline);
        emulator
            .ok_addressed(
                row.region,
                Some(row.host),
                "CreatePipeline",
                &json!({"pipeline": declaration}),
            )
            .await;

        let published = entry(&emulator, row.region, &json!({}), row.id).await;
        let template = published["settings"]["entityUrlTemplate"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: this action type publishes a deep link, got {published}",
                    row.case
                )
            })
            .to_string();

        // The link the published template resolves to for this action, read at this
        // endpoint: the console a client of this deployment reaches is the emulator it is
        // talking to.
        let origin = format!("https://{}", row.host);
        let mut expected = template
            .replace(CATALOG_CONSOLE_PLACEHOLDER, &origin)
            .replace(CATALOG_REGION_PLACEHOLDER, row.region);
        for (property, value) in row.configuration.as_object().into_iter().flatten() {
            let value = value.as_str().unwrap_or_default();
            expected = expected.replace(&format!("{{Config:{property}}}"), value);
        }
        assert!(
            !expected.contains('{') && !expected.contains('}'),
            "case {:?}: the published template's placeholders are all resolved by the \
             read, got {expected:?}",
            row.case
        );
        // A partner's template names the partner's host, and a followed link is announced
        // on this emulator whatever host its template named.
        let expected = match expected.split_once("://") {
            Some((_, rest)) => match rest.find(['/', '?', '#']) {
                Some(at) => format!("{origin}{}", &rest[at..]),
                None => origin.clone(),
            },
            None => format!("{origin}/{expected}"),
        };

        let state = emulator
            .ok_addressed(
                row.region,
                Some(row.host),
                "GetPipelineState",
                &json!({"name": pipeline}),
            )
            .await;
        let reported = state["stageStates"][stage_index]["actionStates"][0]
            .get("entityUrl")
            .and_then(Value::as_str);
        assert_eq!(
            reported,
            Some(expected.as_str()),
            "case {:?}: expected the published template resolved for this read \
             ({expected:?}), got {reported:?} in {state}",
            row.case
        );
    }
}
