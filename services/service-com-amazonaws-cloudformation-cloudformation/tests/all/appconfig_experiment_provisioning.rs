// SPDX-License-Identifier: CC0-1.0

//! The AWS AppConfig EXPERIMENT a stack declares, end to end: the definition exists in
//! AppConfig itself, under the identifier the stack publishes.
//!
//! RULE: for a resource type whose owning service MINTS the resource's identifier, the stack
//! creates the resource through that service's own create and publishes the identifier THAT
//! service answered as the resource's physical id — so the value a client reads out of `Ref`,
//! out of `Fn::GetAtt Id`, out of `DescribeStackResources` or out of a stack output is one
//! that service accepts, and every follow-on call made with it resolves.
//! `AWS::AppConfig::ExperimentDefinition` is such a resource:
//! `CreateExperimentDefinition` takes the definition's `Name` and no identifier for it, and
//! answers the `Id` AppConfig minted — modelled `Id` with `@pattern ^[a-z0-9]{4,7}$`
//! (`smithy_query(query="operation",operation="CreateExperimentDefinition")` on that service's
//! model), which no name CloudFormation decides could satisfy, while that type's own `Name` is
//! `NameWithReservedAwsPrefix`, `^(?!AWS\.).{1,64}$` — a different value space entirely.
//!
//! `appconfig_estate_provisioning.rs` is the suite for the four types of the estate the
//! definition is declared INSIDE, and this one is the suite for the definition itself; the
//! wire harness, the id shape and the reads are shared with it, so one reading of AppConfig's
//! own `restJson1` wire serves both.
//!
//! The rows differ along what the rule generalises over: whether the template NAMES the
//! definition or leaves CloudFormation to name it, whether the resources it is scoped to are
//! named by `Ref` or by `Fn::GetAtt <Type>Id`, whether the optional members of the create are
//! stated or left out, and how many treatments the definition compares. The refusing side is a
//! declaration that states none of a property the create requires: nothing is created for it
//! and the stack does not report success.

use serde_json::{json, Value};
use service_com_amazonaws_cloudformation_cloudformation::state::status;
use smithy_server_runtime::MultiServiceRouter;

use crate::appconfig_estate_provisioning::{
    appconfig, id_of, is_appconfig_id, output, outputs, physical_ids,
};
use crate::stack_lifecycle::{
    call, create_stack, deploy, describe_stack, member, router, wait_for_the_transition, xml_text,
};

/// The status AppConfig reports a definition nothing has run yet in, and the one it reports
/// once a run has started: `ExperimentDefinitionStatus` is `ACTIVE | IDLE | ARCHIVED`
/// (`smithy_query(query="shape",shape="ExperimentDefinitionStatus")`).
const IDLE: &str = "IDLE";
const ACTIVE: &str = "ACTIVE";

/// The status AppConfig reports a run it has just started in (`ExperimentRunStatus`).
const RUNNING: &str = "RUNNING";

/// One treatment as `AWS::AppConfig::ExperimentDefinition` declares it: the traffic `Weight`
/// with the feature flag value served to the users assigned to the treatment stated INLINE
/// beside it, which the provider carries under the member `CreateExperimentDefinition` takes
/// that value in.
fn treatment(weight: u32, enabled: bool) -> Value {
    json!({ "Weight": weight, "Enabled": enabled })
}

/// The estate an experiment definition is declared inside: the application, the environment
/// the experiment runs in and the configuration profile that stores the feature flag it
/// varies — only a profile whose `Type` stores feature flags holds a flag at all.
fn estate() -> Value {
    json!({
        "Application": {
            "Type": "AWS::AppConfig::Application",
            "Properties": { "Name": "an-experiment-application" }
        },
        "Environment": {
            "Type": "AWS::AppConfig::Environment",
            "Properties": {
                "ApplicationId": { "Ref": "Application" },
                "Name": "an-experiment-environment"
            }
        },
        "Profile": {
            "Type": "AWS::AppConfig::ConfigurationProfile",
            "Properties": {
                "ApplicationId": { "Ref": "Application" },
                "Name": "an-experiment-profile",
                "LocationUri": "hosted",
                "Type": "AWS.AppConfig.FeatureFlags"
            }
        }
    })
}

/// One row of the table: a whole template declaring an experiment definition over that
/// estate, and what the definition AppConfig holds is expected to report.
struct Experiment {
    case: &'static str,
    stack: &'static str,
    /// The template body: the estate, the definition, and the outputs a client reads the
    /// identifiers out of.
    template: String,
    /// The `Name` the definition is expected to carry, or `None` where CloudFormation named
    /// it — in which case the name the stack reports for the resource is what the definition
    /// must carry.
    name: Option<&'static str>,
    /// The flag key the definition is expected to vary.
    flag_key: &'static str,
    /// The audience rule it is expected to carry.
    audience_rule: &'static str,
    /// The control treatment's traffic weight and the `Enabled` of the flag value it serves,
    /// which the declaration states inline.
    control: (f64, bool),
    /// The same pair per treatment compared against it, in declaration order.
    treatments: &'static [(f64, bool)],
}

/// The experiments the rule is asserted over.
fn experiments() -> Vec<Experiment> {
    vec![
        Experiment {
            case: "a name the template states, the estate named by Ref, every optional member \
                   stated, one treatment",
            stack: "appconfig-experiment-named",
            template: {
                let mut resources = estate();
                resources["Experiment"] = json!({
                    "Type": "AWS::AppConfig::ExperimentDefinition",
                    "Properties": {
                        "ApplicationIdentifier": { "Ref": "Application" },
                        "ConfigurationProfileIdentifier": { "Ref": "Profile" },
                        "EnvironmentIdentifier": { "Ref": "Environment" },
                        "Name": "a-named-experiment",
                        "FlagKey": "checkoutflag",
                        "AudienceRule": "user.tier == \"gold\"",
                        "AudienceDescription": "the gold tier",
                        "Hypothesis": "the new checkout lifts conversion",
                        "LaunchCriteria": "a lift of one point",
                        "Control": treatment(50, false),
                        "Treatments": [{
                            "Weight": 50,
                            "Description": "the new checkout",
                            "Enabled": true,
                            "AttributeValues": { "tier": { "StringValue": "gold" } }
                        }],
                        "Tags": [{ "Key": "Stage", "Value": "beta" }]
                    }
                });
                json!({
                    "Resources": resources,
                    "Outputs": {
                        "ApplicationId": { "Value": { "Ref": "Application" } },
                        "ExperimentRef": { "Value": { "Ref": "Experiment" } },
                        "ExperimentDefinitionId": {
                            "Value": { "Fn::GetAtt": ["Experiment", "Id"] }
                        },
                        "ExperimentName": { "Value": { "Fn::GetAtt": ["Experiment", "Name"] } }
                    }
                })
                .to_string()
            },
            name: Some("a-named-experiment"),
            flag_key: "checkoutflag",
            audience_rule: "user.tier == \"gold\"",
            control: (50.0, false),
            treatments: &[(50.0, true)],
        },
        Experiment {
            case: "a name CloudFormation generates, the estate named by Fn::GetAtt <Type>Id, \
                   only the required members, three treatments",
            stack: "appconfig-experiment-generated",
            template: {
                let mut resources = estate();
                resources["Experiment"] = json!({
                    "Type": "AWS::AppConfig::ExperimentDefinition",
                    "Properties": {
                        "ApplicationIdentifier": {
                            "Fn::GetAtt": ["Application", "ApplicationId"]
                        },
                        "ConfigurationProfileIdentifier": {
                            "Fn::GetAtt": ["Profile", "ConfigurationProfileId"]
                        },
                        "EnvironmentIdentifier": {
                            "Fn::GetAtt": ["Environment", "EnvironmentId"]
                        },
                        "FlagKey": "searchranking",
                        "AudienceRule": "true",
                        "Control": treatment(40, false),
                        "Treatments": [
                            treatment(20, true),
                            { "Weight": "20", "Enabled": false },
                            treatment(20, true)
                        ]
                    }
                });
                json!({
                    "Resources": resources,
                    "Outputs": {
                        "ApplicationId": { "Value": { "Ref": "Application" } },
                        "ExperimentRef": { "Value": { "Ref": "Experiment" } },
                        "ExperimentDefinitionId": {
                            "Value": { "Fn::GetAtt": ["Experiment", "Id"] }
                        },
                        "ExperimentName": { "Value": { "Fn::GetAtt": ["Experiment", "Name"] } }
                    }
                })
                .to_string()
            },
            name: None,
            flag_key: "searchranking",
            audience_rule: "true",
            control: (40.0, false),
            treatments: &[(20.0, true), (20.0, false), (20.0, true)],
        },
    ]
}

/// Read one experiment definition back through AppConfig's own wire, by the application and
/// the definition identifier the stack published — the call the reported defect answered
/// `ResourceNotFoundException` for.
async fn get_experiment_definition(
    router: &MultiServiceRouter,
    application_id: &str,
    definition_id: &str,
) -> (u16, Value) {
    appconfig(
        router,
        "GET",
        &format!("/applications/{application_id}/experimentdefinitions/{definition_id}"),
        None,
    )
    .await
}

/// The definition a stack declared exists in AppConfig under the id the stack publishes, that
/// id is of the form the owning service mints, and `Ref`, `Fn::GetAtt Id` and the
/// per-resource report all carry that one value.
#[tokio::test]
async fn a_declared_experiment_definition_exists_under_the_published_id() {
    for experiment in experiments() {
        let router = router();
        let Experiment {
            case,
            stack,
            template,
            name,
            flag_key,
            audience_rule,
            control,
            treatments,
        } = &experiment;
        deploy(&router, stack, template).await;

        let reported = physical_ids(&router, case, stack).await;
        let published = outputs(&router, case, stack).await;
        let application_id = output(case, &published, "ApplicationId");
        let definition_id = output(case, &published, "ExperimentDefinitionId");
        let definition_ref = output(case, &published, "ExperimentRef");
        let reported_name = output(case, &published, "ExperimentName");

        assert!(
            is_appconfig_id(&definition_id),
            "case {case:?}: expected Fn::GetAtt Id to be an id of the form AppConfig mints \
             (4-7 lowercase alphanumerics), got {definition_id:?}"
        );
        assert_eq!(
            definition_ref, definition_id,
            "case {case:?}: expected Ref and Fn::GetAtt Id to be the one identity, got \
             {definition_ref:?} and {definition_id:?}"
        );
        let physical = id_of(case, &reported, "Experiment");
        assert_eq!(
            physical, definition_id,
            "case {case:?}: expected the reported physical resource id to be the published id, \
             got {physical:?} and {definition_id:?}"
        );

        let (status, document) =
            get_experiment_definition(&router, &application_id, &definition_id).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected GetExperimentDefinition({application_id}, \
             {definition_id}) to answer 200, got {status} with {document}"
        );
        assert_eq!(
            document.get("Id").and_then(Value::as_str),
            Some(definition_id.as_str()),
            "case {case:?}: expected the definition to report the published id, got {document}"
        );
        assert_eq!(
            document.get("ApplicationId").and_then(Value::as_str),
            Some(application_id.as_str()),
            "case {case:?}: expected the definition to belong to the published application, \
             got {document}"
        );
        // The NAME the create was made under is the name CloudFormation decided — the one the
        // declaration asked for, or the one the naming rules generated, which is the name the
        // stack reports for the resource.
        let expected_name = name.unwrap_or(reported_name.as_str());
        assert_eq!(
            document.get("Name").and_then(Value::as_str),
            Some(expected_name),
            "case {case:?}: expected the definition to carry the name {expected_name:?}, got \
             {document}"
        );
        assert_eq!(
            document.get("FlagKey").and_then(Value::as_str),
            Some(*flag_key),
            "case {case:?}: expected the declared flag key, got {document}"
        );
        assert_eq!(
            document.get("AudienceRule").and_then(Value::as_str),
            Some(*audience_rule),
            "case {case:?}: expected the declared audience rule, got {document}"
        );
        let actual_treatments = document
            .get("Treatments")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            actual_treatments.len(),
            treatments.len(),
            "case {case:?}: expected {} declared treatments, got {actual_treatments:?}",
            treatments.len()
        );
        // The flag value a treatment serves is stated INLINE in the declaration and reported
        // by AppConfig under the member its own model nests it in, so the declared `Enabled`
        // is the one the definition serves — and the weight is the number the declaration
        // spells, in whichever of the two spellings a template gives one.
        for (index, (weight, enabled)) in treatments.iter().enumerate() {
            let reported = &actual_treatments[index];
            assert_eq!(
                reported.get("Weight").and_then(Value::as_f64),
                Some(*weight),
                "case {case:?}: expected treatment {index} to carry the weight {weight}, got \
                 {reported}"
            );
            assert_eq!(
                reported
                    .pointer("/FlagValue/Enabled")
                    .and_then(Value::as_bool),
                Some(*enabled),
                "case {case:?}: expected treatment {index} to serve the flag value \
                 {enabled:?}, got {reported}"
            );
        }
        let (control_weight, control_enabled) = control;
        let reported_control = document.get("Control").cloned().unwrap_or_default();
        assert_eq!(
            reported_control.get("Weight").and_then(Value::as_f64),
            Some(*control_weight),
            "case {case:?}: expected the control to carry the weight {control_weight}, got \
             {reported_control}"
        );
        assert_eq!(
            reported_control
                .pointer("/FlagValue/Enabled")
                .and_then(Value::as_bool),
            Some(*control_enabled),
            "case {case:?}: expected the control to serve the flag value {control_enabled:?}, \
             got {reported_control}"
        );
        // Nothing has run the definition yet, which is the one status AppConfig reports such a
        // definition in.
        assert_eq!(
            document.get("Status").and_then(Value::as_str),
            Some(IDLE),
            "case {case:?}: expected a definition no run has started to be {IDLE}, got \
             {document}"
        );
        // The definition is scoped to the environment and the profile the template named by
        // the identifiers the stack itself published for them.
        for (member_name, logical_id) in [
            ("EnvironmentId", "Environment"),
            ("ConfigurationProfileId", "Profile"),
        ] {
            let expected = id_of(case, &reported, logical_id);
            assert_eq!(
                document.get(member_name).and_then(Value::as_str),
                Some(expected.as_str()),
                "case {case:?}: expected the definition's {member_name} to be {logical_id:?}'s \
                 own id {expected:?}, got {document}"
            );
        }
    }
}

/// Every member a declared treatment carries reaches the definition, in the position
/// `TreatmentInput` takes it: the treatment's own members as its own, and the members of the
/// flag value it serves under the member that value is nested in.
#[tokio::test]
async fn a_treatments_declared_members_reach_the_definition() {
    let router = router();
    let experiment = experiments().remove(0);
    let case = "a treatment stating a description and the attribute values of its flag value";
    let stack = "appconfig-experiment-treatment-members";
    deploy(&router, stack, &experiment.template).await;

    let published = outputs(&router, case, stack).await;
    let application_id = output(case, &published, "ApplicationId");
    let definition_id = output(case, &published, "ExperimentDefinitionId");
    let (status, document) =
        get_experiment_definition(&router, &application_id, &definition_id).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected GetExperimentDefinition to answer 200, got {status} with \
         {document}"
    );
    let treatment = document
        .pointer("/Treatments/0")
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        treatment.get("Description").and_then(Value::as_str),
        Some("the new checkout"),
        "case {case:?}: expected the declared treatment description, got {treatment}"
    );
    assert_eq!(
        treatment
            .pointer("/FlagValue/AttributeValues/tier/StringValue")
            .and_then(Value::as_str),
        Some("gold"),
        "case {case:?}: expected the declared attribute value under the flag value, got \
         {treatment}"
    );
}

/// The follow-on calls a client makes with the identifier the stack published resolve: a run
/// starts on the definition, and the definition AppConfig reports then carries the status a
/// started run puts it in.
#[tokio::test]
async fn a_run_starts_on_the_published_experiment_definition() {
    let router = router();
    let experiment = experiments().remove(0);
    let case = "a run started on the published identifier";
    let stack = experiment.stack;
    deploy(&router, stack, &experiment.template).await;

    let published = outputs(&router, case, stack).await;
    let application_id = output(case, &published, "ApplicationId");
    let definition_id = output(case, &published, "ExperimentDefinitionId");

    let (status, document) = appconfig(
        &router,
        "POST",
        &format!(
            "/applications/{application_id}/experimentdefinitions/{definition_id}/experimentruns"
        ),
        Some(&json!({})),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected StartExperimentRun on the published identifier to answer 201, \
         got {status} with {document}"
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
        Some(definition_id.as_str()),
        "case {case:?}: expected the run to name the published definition, got {document}"
    );

    let (status, document) =
        get_experiment_definition(&router, &application_id, &definition_id).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected GetExperimentDefinition to answer 200, got {status} with \
         {document}"
    );
    assert_eq!(
        document.get("Status").and_then(Value::as_str),
        Some(ACTIVE),
        "case {case:?}: expected a definition with a started run to be {ACTIVE}, got {document}"
    );
}

/// Deleting the stack takes the definition away in AppConfig: the identifier the stack
/// published no longer resolves, so the stack's deletion really removed what its creation
/// really made.
#[tokio::test]
async fn deleting_the_stack_removes_the_experiment_definition() {
    let router = router();
    let experiment = experiments().remove(1);
    let case = "the definition's own deletion";
    let stack = experiment.stack;
    deploy(&router, stack, &experiment.template).await;

    let published = outputs(&router, case, stack).await;
    let application_id = output(case, &published, "ApplicationId");
    let definition_id = output(case, &published, "ExperimentDefinitionId");

    let (status, body) = call(&router, "DeleteStack", &[member("StackName", stack)]).await;
    assert_eq!(
        status, 200,
        "case {case:?}: DeleteStack answered {status} with {body}"
    );
    wait_for_the_transition().await;

    let (status, document) =
        get_experiment_definition(&router, &application_id, &definition_id).await;
    assert_eq!(
        status, 404,
        "case {case:?}: expected the definition to be gone from AppConfig, got {status} with \
         {document}"
    );
    // The application the definition lived in is gone with it: AppConfig refuses the delete of
    // an application that still holds an experiment definition, so an application that is gone
    // is one whose definition the stack really removed rather than only archived.
    let (status, document) =
        appconfig(&router, "GET", &format!("/applications/{application_id}"), None).await;
    assert_eq!(
        status, 404,
        "case {case:?}: expected the application to be gone from AppConfig, got {status} with \
         {document}"
    );
}

/// A CHANGED declaration reaches the definition that exists, in place: the members
/// `UpdateExperimentDefinition` takes are applied to the definition the stack already
/// published, which keeps its identity, and the change is observable through a later read.
#[tokio::test]
async fn a_changed_declaration_reaches_the_definition_in_place() {
    let router = router();
    let experiment = experiments().remove(0);
    let case = "a changed hypothesis, audience rule and treatment list";
    let stack = "appconfig-experiment-updated";
    deploy(&router, stack, &experiment.template).await;

    let published = outputs(&router, case, stack).await;
    let application_id = output(case, &published, "ApplicationId");
    let definition_id = output(case, &published, "ExperimentDefinitionId");

    let mut updated: Value =
        serde_json::from_str(&experiment.template).expect("the template is JSON");
    let properties = &mut updated["Resources"]["Experiment"]["Properties"];
    properties["Hypothesis"] = json!("the new checkout lifts retention");
    properties["AudienceRule"] = json!("user.tier == \"silver\"");
    properties["Treatments"] = json!([treatment(30, false), treatment(30, true)]);
    let (status, body) = call(
        &router,
        "UpdateStack",
        &[
            member("StackName", stack),
            member("TemplateBody", &updated.to_string()),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected UpdateStack to accept the changed template, got {status} with \
         {body}"
    );
    wait_for_the_transition().await;
    let (status, body) = describe_stack(&router, stack).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected DescribeStacks to answer, got {status} with {body}"
    );
    assert_eq!(
        xml_text(&body, "StackStatus").as_deref(),
        Some(status::UPDATE_COMPLETE),
        "case {case:?}: expected the update to complete, got {body}"
    );
    // The definition was CHANGED, not replaced: the identifier the stack published before the
    // update is still the one it publishes and the one AppConfig holds the definition under.
    let republished = outputs(&router, case, stack).await;
    assert_eq!(
        output(case, &republished, "ExperimentDefinitionId"),
        definition_id,
        "case {case:?}: expected the definition to keep its identity across the update, got \
         {republished:?}"
    );

    let (status, document) =
        get_experiment_definition(&router, &application_id, &definition_id).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected GetExperimentDefinition to answer 200, got {status} with \
         {document}"
    );
    assert_eq!(
        document.get("Hypothesis").and_then(Value::as_str),
        Some("the new checkout lifts retention"),
        "case {case:?}: expected the changed hypothesis, got {document}"
    );
    assert_eq!(
        document.get("AudienceRule").and_then(Value::as_str),
        Some("user.tier == \"silver\""),
        "case {case:?}: expected the changed audience rule, got {document}"
    );
    let reported = document
        .get("Treatments")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        reported.len(),
        2,
        "case {case:?}: expected the two treatments the declaration now states, got {reported:?}"
    );
    for (index, enabled) in [false, true].into_iter().enumerate() {
        let treatment = &reported[index];
        assert_eq!(
            treatment.get("Weight").and_then(Value::as_f64),
            Some(30.0),
            "case {case:?}: expected treatment {index} to carry the changed weight, got \
             {treatment}"
        );
        assert_eq!(
            treatment
                .pointer("/FlagValue/Enabled")
                .and_then(Value::as_bool),
            Some(enabled),
            "case {case:?}: expected treatment {index} to serve the changed flag value \
             {enabled:?}, got {treatment}"
        );
    }
}

/// One declaration that states none of a property `CreateExperimentDefinition` requires, or
/// one the owning service will not create a definition against.
struct Incomplete {
    case: &'static str,
    stack: &'static str,
    /// The experiment definition's own properties.
    properties: Value,
}

/// The refusing rows: one per required member of the create a declaration can leave out,
/// plus a treatment carrying a member no call of the owning service applies and a
/// `Treatments` that describes no treatment at all.
fn incomplete_experiments() -> Vec<Incomplete> {
    let complete = json!({
        "ApplicationIdentifier": { "Ref": "Application" },
        "ConfigurationProfileIdentifier": { "Ref": "Profile" },
        "EnvironmentIdentifier": { "Ref": "Environment" },
        "Name": "an-incomplete-experiment",
        "FlagKey": "checkoutflag",
        "AudienceRule": "true",
        "Control": treatment(50, false),
        "Treatments": [treatment(50, true)]
    });
    let without = |property: &str| -> Value {
        let mut properties = complete.clone();
        properties
            .as_object_mut()
            .expect("the properties are an object")
            .remove(property);
        properties
    };
    vec![
        Incomplete {
            case: "an experiment definition naming no application",
            stack: "appconfig-experiment-without-application",
            properties: without("ApplicationIdentifier"),
        },
        Incomplete {
            case: "an experiment definition naming no configuration profile",
            stack: "appconfig-experiment-without-profile",
            properties: without("ConfigurationProfileIdentifier"),
        },
        Incomplete {
            case: "an experiment definition naming no environment",
            stack: "appconfig-experiment-without-environment",
            properties: without("EnvironmentIdentifier"),
        },
        Incomplete {
            case: "an experiment definition stating no flag key",
            stack: "appconfig-experiment-without-flag-key",
            properties: without("FlagKey"),
        },
        Incomplete {
            case: "an experiment definition stating no audience rule",
            stack: "appconfig-experiment-without-audience-rule",
            properties: without("AudienceRule"),
        },
        Incomplete {
            case: "an experiment definition stating no control treatment",
            stack: "appconfig-experiment-without-control",
            properties: without("Control"),
        },
        Incomplete {
            case: "an experiment definition stating no treatments",
            stack: "appconfig-experiment-without-treatments",
            properties: without("Treatments"),
        },
        Incomplete {
            case: "a treatment carrying a member no call of the owning service applies",
            stack: "appconfig-experiment-unapplied-treatment-member",
            properties: {
                let mut properties = complete.clone();
                properties["Treatments"] =
                    json!([{ "Weight": 50, "Enabled": true, "Variant": "b" }]);
                properties
            },
        },
        Incomplete {
            case: "a treatments property that describes no treatment at all",
            stack: "appconfig-experiment-malformed-treatments",
            properties: {
                let mut properties = complete.clone();
                properties["Treatments"] = json!("a-treatment");
                properties
            },
        },
    ]
}

/// A declaration the owning service could not create a definition from fails the resource:
/// the stack does not report `CREATE_COMPLETE`, so nothing publishes an identifier for a
/// definition nobody created.
#[tokio::test]
async fn an_incomplete_experiment_declaration_fails_the_resource() {
    let router = router();
    for incomplete in incomplete_experiments() {
        let Incomplete {
            case,
            stack,
            properties,
        } = &incomplete;
        let mut resources = estate();
        resources["Experiment"] = json!({
            "Type": "AWS::AppConfig::ExperimentDefinition",
            "Properties": properties
        });
        let template = json!({ "Resources": resources }).to_string();
        let (status, body) = create_stack(&router, stack, &template, &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected CreateStack to accept the template, got {status} with \
             {body}"
        );
        wait_for_the_transition().await;
        let (status, body) = describe_stack(&router, stack).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected DescribeStacks to answer, got {status} with {body}"
        );
        let reported = xml_text(&body, "StackStatus").unwrap_or_default();
        assert_ne!(
            reported, "CREATE_COMPLETE",
            "case {case:?}: expected the stack NOT to report the create complete, got {body}"
        );
    }
}
