// SPDX-License-Identifier: CC0-1.0

//! The identifier a stack PUBLISHES for an `AWS::AppConfig::ExperimentDefinition`, and every
//! AppConfig call a client then makes with it.
//!
//! RULE: for a resource type whose owning service MINTS the resource's identifier, the stack
//! creates the resource through that service's own create and publishes the identifier THAT
//! service answered as the resource's physical id — so `Ref`, `Fn::GetAtt Id`,
//! `DescribeStackResources` and a stack output all carry that one value, and every follow-on
//! call made with it resolves. For an experiment definition the two value spaces are disjoint:
//! `ExperimentDefinition$Id` targets `Id`, `@pattern ^[a-z0-9]{4,7}$`, while the `Name` the
//! definition is created under targets `NameWithReservedAwsPrefix`, `@pattern ^(?!AWS\.).{1,64}$`
//! (`smithy_query(query="operation",operation="CreateExperimentDefinition")` and
//! `smithy_query(query="shape",shape="NameWithReservedAwsPrefix")` on AWS AppConfig's model), so
//! a stack that published the NAME would publish a value no AppConfig call resolves.
//!
//! `appconfig_experiment_provisioning.rs` is the suite for WHAT the declaration puts on the
//! definition (its members, its treatments, its deletion); this one is the suite for the
//! published IDENTITY and for the calls a client addresses by it, which is why it lives beside
//! that file rather than inside it. The rows differ along how the definition's NAME is
//! decided — the dimension the rule generalises over, because it is the name space the
//! identifier must not come from: a name a stack parameter resolves to, a name built from one
//! by `Fn::Join`, a name the template states outright, and no name at all, which leaves
//! CloudFormation to decide one. The treatment count varies with them, so no row is the
//! previous row renamed.
//!
//! Everything goes over the wire each service speaks through the one router `harness.rs`
//! builds — the CloudFormation calls over its awsQuery wire, the AppConfig calls over that
//! service's own `restJson1` wire — so what is asserted is what a client that deploys the
//! template and then calls AppConfig observes.

use serde_json::{json, Value};
use service_com_amazonaws_cloudformation_cloudformation::state::status;
use smithy_server_runtime::MultiServiceRouter;

use crate::appconfig_estate_provisioning::{
    appconfig, id_of, is_appconfig_id, output, outputs, physical_ids,
};
use crate::stack_lifecycle::{create_stack, member, router, settled_stack, xml_text};

/// The statuses a definition reports: `ExperimentDefinitionStatus` is `ACTIVE | IDLE |
/// ARCHIVED` (`smithy_query(query="shape",shape="ExperimentDefinitionStatus")`), and a
/// definition no run is in flight on is the IDLE one.
const IDLE: &str = "IDLE";
/// See [`IDLE`].
const ACTIVE: &str = "ACTIVE";

/// The statuses a RUN reports: `ExperimentRunStatus` is `RUNNING | DONE`
/// (`smithy_query(query="shape",shape="ExperimentRunStatus")`).
const RUNNING: &str = "RUNNING";
/// See [`RUNNING`].
const DONE: &str = "DONE";

/// The logical id of the definition in every template below.
const EXPERIMENT: &str = "Experiment";

/// One treatment as `AWS::AppConfig::ExperimentDefinition` declares it: the traffic weight
/// with the feature flag value served to the users assigned to it stated inline beside it.
/// `Weight` is a modelled float with a minimum of 0 and no maximum
/// (`smithy_query(query="shape",shape="Weight")`).
fn treatment(weight: u32, enabled: bool) -> Value {
    json!({ "Weight": weight, "Enabled": enabled })
}

/// The control's weight and one weight per treatment, for a definition comparing `treatments`
/// of them: the traffic is split evenly and the control keeps the remainder.
fn weights(treatments: u32) -> (u32, Vec<u32>) {
    let share = 100 / (treatments + 1);
    (100 - share * treatments, vec![share; treatments as usize])
}

/// The estate an experiment definition is declared inside: the application it belongs to, the
/// environment the experiment runs in and the configuration profile that stores the feature
/// flag it varies — only a profile whose `Type` stores feature flags holds a flag at all.
fn estate() -> Value {
    json!({
        "Application": {
            "Type": "AWS::AppConfig::Application",
            "Properties": { "Name": "a-published-identity-application" }
        },
        "Environment": {
            "Type": "AWS::AppConfig::Environment",
            "Properties": {
                "ApplicationId": { "Ref": "Application" },
                "Name": "a-published-identity-environment"
            }
        },
        "Profile": {
            "Type": "AWS::AppConfig::ConfigurationProfile",
            "Properties": {
                "ApplicationId": { "Ref": "Application" },
                "Name": "a-published-identity-profile",
                "LocationUri": "hosted",
                "Type": "AWS.AppConfig.FeatureFlags"
            }
        }
    })
}

/// A whole template: the estate, one experiment definition whose `Name` is decided the way
/// `name` says (or left for CloudFormation to decide where it is `None`), and the outputs a
/// client reads the published identifiers out of — which is the only way a template can
/// publish them.
fn template(parameters: Value, name: Option<Value>, treatments: u32) -> String {
    let (control, treatment_weights) = weights(treatments);
    let mut properties = json!({
        "ApplicationIdentifier": { "Ref": "Application" },
        "ConfigurationProfileIdentifier": { "Ref": "Profile" },
        "EnvironmentIdentifier": { "Ref": "Environment" },
        "FlagKey": "checkoutflag",
        "AudienceRule": "true",
        "Control": treatment(control, false),
        "Treatments": treatment_weights
            .into_iter()
            .map(|weight| treatment(weight, true))
            .collect::<Vec<Value>>()
    });
    if let Some(name) = name {
        properties["Name"] = name;
    }
    let mut resources = estate();
    resources[EXPERIMENT] = json!({
        "Type": "AWS::AppConfig::ExperimentDefinition",
        "Properties": properties
    });
    let mut document = json!({
        "Resources": resources,
        "Outputs": {
            "ApplicationId": { "Value": { "Ref": "Application" } },
            "ExperimentRef": { "Value": { "Ref": EXPERIMENT } },
            "ExperimentDefinitionId": { "Value": { "Fn::GetAtt": [EXPERIMENT, "Id"] } },
            "ExperimentName": { "Value": { "Fn::GetAtt": [EXPERIMENT, "Name"] } }
        }
    });
    if !parameters.is_null() {
        document["Parameters"] = parameters;
    }
    document.to_string()
}

/// One row of the table: a template, the parameters it is deployed with, and the name the
/// definition is expected to carry.
struct Published {
    case: &'static str,
    stack: &'static str,
    parameters: Vec<(String, String)>,
    template: String,
    /// The `Name` the definition must carry, or `None` where CloudFormation decided it — in
    /// which case the name the stack publishes for the resource is the one it must carry.
    name: Option<String>,
    /// How many treatments the definition compares, beside its control.
    treatments: usize,
}

/// The published identities the rule is asserted over.
fn published() -> Vec<Published> {
    vec![
        Published {
            case: "a name a stack parameter resolves to, one treatment",
            stack: "appconfig-experiment-identity-parameter",
            parameters: vec![(
                "ExperimentName".to_string(),
                "checkout-experiment-9f2c41ab".to_string(),
            )],
            template: template(
                json!({ "ExperimentName": { "Type": "String" } }),
                Some(json!({ "Ref": "ExperimentName" })),
                1,
            ),
            name: Some("checkout-experiment-9f2c41ab".to_string()),
            treatments: 1,
        },
        Published {
            case: "a name Fn::Join builds from a parameter, three treatments",
            stack: "appconfig-experiment-identity-joined",
            parameters: vec![("Prefix".to_string(), "launch".to_string())],
            template: template(
                json!({ "Prefix": { "Type": "String" } }),
                Some(json!({
                    "Fn::Join": ["-", [{ "Ref": "Prefix" }, "checkout", "experiment"]]
                })),
                3,
            ),
            name: Some("launch-checkout-experiment".to_string()),
            treatments: 3,
        },
        Published {
            case: "a name the template states outright, two treatments",
            stack: "appconfig-experiment-identity-stated",
            parameters: Vec::new(),
            template: template(Value::Null, Some(json!("a-stated-experiment-name")), 2),
            name: Some("a-stated-experiment-name".to_string()),
            treatments: 2,
        },
        Published {
            case: "no name at all, so CloudFormation decides one, one treatment",
            stack: "appconfig-experiment-identity-generated",
            parameters: Vec::new(),
            template: template(Value::Null, None, 1),
            name: None,
            treatments: 1,
        },
    ]
}

/// Deploy one row and wait for the stack to settle, polling for the CONDITION the shared
/// waiter polls for rather than for any span of time.
async fn deploy(router: &MultiServiceRouter, row: &Published) {
    let mut extra = Vec::new();
    for (position, (key, value)) in row.parameters.iter().enumerate() {
        let index = position + 1;
        extra.push(member(&format!("Parameters.member.{index}.ParameterKey"), key));
        extra.push(member(
            &format!("Parameters.member.{index}.ParameterValue"),
            value,
        ));
    }
    let (status_code, body) = create_stack(router, row.stack, &row.template, &extra).await;
    assert_eq!(
        status_code, 200,
        "case {:?}: CreateStack answered {status_code} with {body}",
        row.case
    );
    let settled = settled_stack(router, row.case, row.stack).await;
    assert_eq!(
        xml_text(&settled, "StackStatus").as_deref(),
        Some(status::CREATE_COMPLETE),
        "case {:?}: expected the stack to reach {:?}, got {settled}",
        row.case,
        status::CREATE_COMPLETE
    );
}

/// What the stack published for the definition: the application id, the definition id and the
/// name, each read out of the stack's own outputs.
struct Identity {
    application_id: String,
    definition_id: String,
    name: String,
}

/// Read the published identity of one row, asserting every place the stack reports the
/// definition's identity carries the one value and that the value is of the form the owning
/// service mints rather than the name the definition was created under.
async fn identity(router: &MultiServiceRouter, row: &Published) -> Identity {
    let case = row.case;
    let reported = physical_ids(router, case, row.stack).await;
    let values = outputs(router, case, row.stack).await;
    let application_id = output(case, &values, "ApplicationId");
    let definition_id = output(case, &values, "ExperimentDefinitionId");
    let definition_ref = output(case, &values, "ExperimentRef");
    let published_name = output(case, &values, "ExperimentName");

    let expected_name = row.name.clone().unwrap_or_else(|| published_name.clone());
    assert_eq!(
        published_name, expected_name,
        "case {case:?}: expected Fn::GetAtt Name to report the name the definition was \
         created under, got {published_name:?}"
    );
    assert!(
        is_appconfig_id(&definition_id),
        "case {case:?}: expected Fn::GetAtt Id to be an identifier of the form AppConfig \
         mints (4-7 lowercase alphanumerics), got {definition_id:?}"
    );
    assert_ne!(
        definition_id, expected_name,
        "case {case:?}: expected the published identifier to be the minted id rather than \
         the definition's name, got {definition_id:?}"
    );
    assert!(
        !is_appconfig_id(&expected_name),
        "case {case:?}: expected the definition's name to be outside the id value space, so \
         the two cannot be confused, got {expected_name:?}"
    );
    assert_eq!(
        definition_ref, definition_id,
        "case {case:?}: expected Ref and Fn::GetAtt Id to be the one identity, got \
         {definition_ref:?} and {definition_id:?}"
    );
    let physical = id_of(case, &reported, EXPERIMENT);
    assert_eq!(
        physical, definition_id,
        "case {case:?}: expected the reported physical resource id to be the published id, \
         got {physical:?} and {definition_id:?}"
    );
    assert!(
        is_appconfig_id(&application_id),
        "case {case:?}: expected the published application id to be one AppConfig minted, \
         got {application_id:?}"
    );

    Identity {
        application_id,
        definition_id,
        name: expected_name,
    }
}

/// `GET /applications/{ApplicationIdentifier}/experimentdefinitions/{ExperimentDefinitionIdentifier}`
/// — the call the reported defect answered `ResourceNotFoundException` for.
async fn get_experiment_definition(
    router: &MultiServiceRouter,
    identity: &Identity,
) -> (u16, Value) {
    appconfig(
        router,
        "GET",
        &format!(
            "/applications/{}/experimentdefinitions/{}",
            identity.application_id, identity.definition_id
        ),
        None,
    )
    .await
}

/// The status the definition reports on a read addressed by the published identifier.
async fn reported_status(router: &MultiServiceRouter, case: &str, identity: &Identity) -> String {
    let (status_code, document) = get_experiment_definition(router, identity).await;
    assert_eq!(
        status_code, 200,
        "case {case:?}: expected GetExperimentDefinition on the published identifier to \
         answer 200, got {status_code} with {document}"
    );
    document
        .get("Status")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("case {case:?}: expected a Status, got {document}"))
        .to_string()
}

/// The definition a stack declared is readable in AppConfig under the identifier the stack
/// published, and that read reports the definition the declaration describes.
#[tokio::test]
async fn the_published_identifier_reads_the_definition_back() {
    for row in published() {
        let router = router();
        let case = row.case;
        deploy(&router, &row).await;
        let identity = identity(&router, &row).await;

        let (status_code, document) = get_experiment_definition(&router, &identity).await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: expected GetExperimentDefinition({}, {}) to answer 200, got \
             {status_code} with {document}",
            identity.application_id, identity.definition_id
        );
        assert_eq!(
            document.get("Id").and_then(Value::as_str),
            Some(identity.definition_id.as_str()),
            "case {case:?}: expected the definition to report the published id, got {document}"
        );
        assert_eq!(
            document.get("ApplicationId").and_then(Value::as_str),
            Some(identity.application_id.as_str()),
            "case {case:?}: expected the definition to belong to the published application, \
             got {document}"
        );
        assert_eq!(
            document.get("Name").and_then(Value::as_str),
            Some(identity.name.as_str()),
            "case {case:?}: expected the definition to carry the name {:?}, got {document}",
            identity.name
        );
        assert_eq!(
            document
                .get("Treatments")
                .and_then(Value::as_array)
                .map(Vec::len),
            Some(row.treatments),
            "case {case:?}: expected {} declared treatments, got {document}",
            row.treatments
        );
        assert_eq!(
            document.get("Status").and_then(Value::as_str),
            Some(IDLE),
            "case {case:?}: expected a definition no run has started to be {IDLE}, got \
             {document}"
        );
    }
}

/// The definition is also LISTED under the application the stack published, under that same
/// identifier: `ListExperimentDefinitions` is bound to `GET /experimentdefinitions` and takes
/// the application as the `application_identifier` query parameter
/// (`smithy_query(query="operation",operation="ListExperimentDefinitions")`).
#[tokio::test]
async fn the_published_identifier_is_listed_under_the_published_application() {
    for row in published() {
        let router = router();
        let case = row.case;
        deploy(&router, &row).await;
        let identity = identity(&router, &row).await;

        let (status_code, document) = appconfig(
            &router,
            "GET",
            &format!(
                "/experimentdefinitions?application_identifier={}",
                identity.application_id
            ),
            None,
        )
        .await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: expected ListExperimentDefinitions to answer 200, got \
             {status_code} with {document}"
        );
        let listed: Vec<(Option<&str>, Option<&str>)> = document
            .get("Items")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .map(|item| {
                        (
                            item.get("Id").and_then(Value::as_str),
                            item.get("Name").and_then(Value::as_str),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            listed,
            vec![(
                Some(identity.definition_id.as_str()),
                Some(identity.name.as_str())
            )],
            "case {case:?}: expected the one declared definition to be listed under the \
             published identifier, got {document}"
        );
    }
}

/// Every follow-on call a client makes with the published identifier resolves, and the
/// definition's own status follows the run those calls start and stop: an update applies to
/// the definition the stack published, a run starts on it and makes it {ACTIVE}, and stopping
/// that run leaves it {IDLE} again.
#[tokio::test]
async fn every_follow_on_call_resolves_on_the_published_identifier() {
    // The two ends of the name dimension: a name a stack parameter resolved to, and a name
    // CloudFormation decided for itself.
    for row in published().into_iter().filter(|row| {
        row.stack == "appconfig-experiment-identity-parameter"
            || row.stack == "appconfig-experiment-identity-generated"
    }) {
        let router = router();
        let case = row.case;
        deploy(&router, &row).await;
        let identity = identity(&router, &row).await;
        let addressed = format!(
            "/applications/{}/experimentdefinitions/{}",
            identity.application_id, identity.definition_id
        );

        // `UpdateExperimentDefinition`: a member the request carries replaces the stored one,
        // and the definition keeps the identity the stack published.
        let hypothesis = "a shorter checkout lifts conversion";
        let (status_code, document) = appconfig(
            &router,
            "PATCH",
            &addressed,
            Some(&json!({ "Hypothesis": hypothesis })),
        )
        .await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: expected UpdateExperimentDefinition on the published identifier \
             to answer 200, got {status_code} with {document}"
        );
        assert_eq!(
            document.get("Id").and_then(Value::as_str),
            Some(identity.definition_id.as_str()),
            "case {case:?}: expected the update to keep the published identity, got {document}"
        );
        let (status_code, document) = get_experiment_definition(&router, &identity).await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: expected the read after the update to answer 200, got \
             {status_code} with {document}"
        );
        assert_eq!(
            document.get("Hypothesis").and_then(Value::as_str),
            Some(hypothesis),
            "case {case:?}: expected the updated hypothesis to be readable back, got {document}"
        );

        // `StartExperimentRun`: the run it mints names the published definition, and the
        // definition itself reports the status a definition with a run in flight holds.
        let (status_code, document) = appconfig(
            &router,
            "POST",
            &format!("{addressed}/experimentruns"),
            Some(&json!({})),
        )
        .await;
        assert_eq!(
            status_code, 201,
            "case {case:?}: expected StartExperimentRun on the published identifier to answer \
             201, got {status_code} with {document}"
        );
        assert_eq!(
            document.get("Status").and_then(Value::as_str),
            Some(RUNNING),
            "case {case:?}: expected the started run to be {RUNNING}, got {document}"
        );
        assert_eq!(
            document
                .get("ExperimentDefinitionId")
                .and_then(Value::as_str),
            Some(identity.definition_id.as_str()),
            "case {case:?}: expected the run to name the published definition, got {document}"
        );
        let run = document
            .get("Run")
            .and_then(Value::as_i64)
            .unwrap_or_else(|| panic!("case {case:?}: expected a Run number, got {document}"));
        let status_now = reported_status(&router, case, &identity).await;
        assert_eq!(
            status_now, ACTIVE,
            "case {case:?}: expected a definition with a started run to be {ACTIVE}, got \
             {status_now:?}"
        );

        // `StopExperimentRun`: the run the published identifier issued ends, and the
        // definition is back to the status a definition with no run in flight holds.
        let (status_code, document) = appconfig(
            &router,
            "PATCH",
            &format!("{addressed}/experimentruns/{run}/stop"),
            Some(&json!({})),
        )
        .await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: expected StopExperimentRun on the published identifier to answer \
             200, got {status_code} with {document}"
        );
        assert_eq!(
            document.get("Status").and_then(Value::as_str),
            Some(DONE),
            "case {case:?}: expected the stopped run to be {DONE}, got {document}"
        );
        assert_eq!(
            document
                .get("ExperimentDefinitionId")
                .and_then(Value::as_str),
            Some(identity.definition_id.as_str()),
            "case {case:?}: expected the stopped run to name the published definition, got \
             {document}"
        );
        let status_now = reported_status(&router, case, &identity).await;
        assert_eq!(
            status_now, IDLE,
            "case {case:?}: expected a definition whose run has ended to be {IDLE} again, got \
             {status_now:?}"
        );
    }
}
