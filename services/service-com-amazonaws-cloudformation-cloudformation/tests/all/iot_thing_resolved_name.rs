// SPDX-License-Identifier: CC0-1.0

//! `AWS::IoT::Thing` whose `ThingName` the template RESOLVES rather than spells: the name the
//! stack publishes is the one AWS IoT registered the thing under, whichever way the template
//! arrived at it.
//!
//! RULE: a declared property of a resource type CloudFormation deploys is the value the
//! template's own resolution yields for it — a `Ref` to a parameter the request supplied, a
//! parameter's `Default`, a pseudo-parameter, a function over either — and the create reaches
//! the owning service with THAT value, so the physical id the stack publishes is a name that
//! service answers for.
//!
//! The rows differ along what the rule generalises over: where the name comes from (a supplied
//! parameter value, a parameter default, `Fn::Sub` over a parameter, `Fn::Sub` over a
//! pseudo-parameter, `Fn::Join` over a parameter and literals) and whether another resource the
//! thing waits for is deployed beside it.
//!
//! Each row drives both services through one router — the CloudFormation calls over the
//! awsQuery wire and the AWS IoT calls over its REST wire — and then USES the device the way a
//! client that deployed the template does: it reads the thing back with `DescribeThing`,
//! attaches a certificate to it with `AttachThingPrincipal`, and reads the attachment back with
//! `ListThingPrincipals`.

use serde_json::{json, Map, Value};

use crate::iot_thing_registry::{
    attach_principal, certificate_arn, described_thing, listed_principals,
};
use crate::stack_lifecycle::{
    create_stack, member, output_value, router, settled_stack, xml_text,
};

/// One deployment: how the template arrives at the thing's name, and the name that must come
/// out of it.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The resolvable the template declares as `ThingName`.
    declared_name: Value,
    /// The parameter the template declares, as `(name, declaration)`, and the value the
    /// request supplies for it where it supplies one.
    parameter: Option<(&'static str, Value)>,
    supplied: Option<&'static str>,
    /// Whether the thing waits for another resource of the same template.
    with_dependency: bool,
    /// The name the resolution must yield, as a function of the stack's name so a row reading
    /// `AWS::StackName` can state it.
    expected: fn(&str) -> String,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a Ref to a parameter the request supplies, behind a dependency",
            stack: "iot-thing-ref-parameter",
            declared_name: json!({"Ref": "ThingName"}),
            parameter: Some(("ThingName", json!({"Type": "String"}))),
            supplied: Some("supplied-sensor"),
            with_dependency: true,
            expected: |_| "supplied-sensor".to_string(),
        },
        Row {
            case: "a Ref to a parameter the request leaves to its default",
            stack: "iot-thing-default-parameter",
            declared_name: json!({"Ref": "ThingName"}),
            parameter: Some((
                "ThingName",
                json!({"Type": "String", "Default": "default-sensor"}),
            )),
            supplied: None,
            with_dependency: false,
            expected: |_| "default-sensor".to_string(),
        },
        Row {
            case: "Fn::Sub over a supplied parameter",
            stack: "iot-thing-substituted",
            declared_name: json!({"Fn::Sub": "${Prefix}-sensor"}),
            parameter: Some(("Prefix", json!({"Type": "String"}))),
            supplied: Some("fleet"),
            with_dependency: true,
            expected: |_| "fleet-sensor".to_string(),
        },
        Row {
            case: "Fn::Sub over the stack's own pseudo-parameter",
            stack: "iot-thing-stack-named",
            declared_name: json!({"Fn::Sub": "${AWS::StackName}-sensor"}),
            parameter: None,
            supplied: None,
            with_dependency: false,
            expected: |stack| format!("{stack}-sensor"),
        },
        Row {
            case: "Fn::Join over a supplied parameter and literals",
            stack: "iot-thing-joined",
            declared_name: json!({
                "Fn::Join": ["_", [{"Ref": "Site"}, "eu", "1"]]
            }),
            parameter: Some(("Site", json!({"Type": "String"}))),
            supplied: Some("depot"),
            with_dependency: false,
            expected: |_| "depot_eu_1".to_string(),
        },
    ]
}

/// The template a row deploys: the thing, the parameter it reads where it declares one, and
/// the VPC it waits for where the row asks for a dependency.
fn template(row: &Row) -> String {
    let mut thing = json!({
        "Type": "AWS::IoT::Thing",
        "Properties": {"ThingName": row.declared_name.clone()}
    });
    let mut resources = json!({});
    if row.with_dependency {
        resources["Vpc"] = json!({
            "Type": "AWS::EC2::VPC",
            "Properties": {"CidrBlock": "10.92.0.0/16"}
        });
        thing["DependsOn"] = json!("Vpc");
    }
    resources["Thing"] = thing;
    let mut document = json!({
        "Resources": resources,
        "Outputs": {"ThingName": {"Value": {"Ref": "Thing"}}}
    });
    if let Some((name, declaration)) = &row.parameter {
        let mut parameters = Map::new();
        parameters.insert((*name).to_string(), declaration.clone());
        document["Parameters"] = Value::Object(parameters);
    }
    document.to_string()
}

/// The extra `CreateStack` members a row needs: the parameter value where it supplies one.
fn request_members(row: &Row) -> Vec<(String, String)> {
    match (&row.parameter, row.supplied) {
        (Some((name, _)), Some(value)) => vec![
            member("Parameters.member.1.ParameterKey", name),
            member("Parameters.member.1.ParameterValue", value),
        ],
        _ => Vec::new(),
    }
}

/// RULE: whichever way the template arrives at `ThingName`, the thing is registered in AWS IoT
/// under that resolved name — so the name the stack publishes resolves there, and the device it
/// stands for can be used through that service at once.
#[tokio::test]
async fn a_resolved_thing_name_is_the_name_the_registry_holds() {
    for row in rows() {
        let case = row.case;
        let router = router();
        let expected = (row.expected)(row.stack);
        let (status, body) = create_stack(
            &router,
            row.stack,
            &template(&row),
            &request_members(&row),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with {body}"
        );
        let body = settled_stack(&router, case, row.stack).await;
        assert_eq!(
            xml_text(&body, "StackStatus").as_deref(),
            Some("CREATE_COMPLETE"),
            "case {case:?}: expected the stack to complete, got {body}"
        );

        // The name the stack PUBLISHES is the resolved one.
        let published = output_value(&body, "ThingName")
            .unwrap_or_else(|| panic!("case {case:?}: no ThingName output in {body}"));
        assert_eq!(
            published, expected,
            "case {case:?}: expected the resolved name {expected:?}, got {published:?}"
        );

        // AWS IoT's own read answers for it — the step a client takes first, and the one a
        // stack that reported a thing nothing registered cannot answer.
        let described = described_thing(&router, &published)
            .await
            .unwrap_or_else(|| panic!("case {case:?}: AWS IoT holds no thing {published:?}"));
        assert_eq!(
            described.get("thingName").and_then(Value::as_str),
            Some(published.as_str()),
            "case {case:?}: expected the thing to answer under the published name, got \
             {described}"
        );

        // And the device is usable: a certificate attaches to it and the attachment is listed.
        let certificate = certificate_arn(&router, case).await;
        let (attached, answer) = attach_principal(&router, &published, &certificate).await;
        assert_eq!(
            attached, 200,
            "case {case:?}: expected AttachThingPrincipal to answer 200 for the deployed \
             thing, got {attached} with {answer}"
        );
        let listed = listed_principals(&router, &published).await;
        assert_eq!(
            listed,
            vec![certificate.clone()],
            "case {case:?}: expected the attached certificate to be listed, got {listed:?}"
        );
    }
}

/// The same registry read for a thing NO stack registered still answers `ResourceNotFoundException`
/// — so the 200 above is the registry's own answer about a thing that is really there, not a
/// reader that resolves every name.
#[tokio::test]
async fn a_name_no_stack_registered_is_held_by_nothing() {
    let router = router();
    let cases: &[(&str, &str)] = &[
        ("a name no template ever declared", "never-declared-sensor"),
        ("a name that only looks resolved", "fleet-sensor"),
    ];
    for (case, name) in cases {
        let described = described_thing(&router, name).await;
        assert!(
            described.is_none(),
            "case {case:?}: expected AWS IoT to hold no thing {name:?}, got {described:?}"
        );
        let certificate = certificate_arn(&router, case).await;
        let (status, answer) = attach_principal(&router, name, &certificate).await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected AttachThingPrincipal to refuse an absent thing with 404, \
             got {status} with {answer}"
        );
    }
}
