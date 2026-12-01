// SPDX-License-Identifier: CC0-1.0

//! An `Fn::GetAtt` reading a property a resource type's schema marks WRITE-ONLY, end to end
//! over the awsQuery wire.
//!
//! RULE: `Fn::GetAtt` "returns the value of an attribute from a resource in the template", and
//! a property a type's schema lists under `writeOnlyProperties` is an input its create carries
//! and no value any read of the resource answers — so it is no attribute of the type and a read
//! of one can never resolve, whatever the declaration states for it. CloudFormation cannot
//! carry such a deployment through: the stack reports `Attribute '<name>' does not exist.` and
//! rolls back. The sentence is its own, and a DIFFERENT one from the sentence for a name the
//! schema does not carry at all (`Requested attribute <name> does not exist in schema for
//! <type>`): the schema HAS a write-only property, so what does not exist is the attribute.
//!
//! The rows span what the rule generalises over: WHICH write-only property is read (each of the
//! three an `AWS::SSM::Parameter` carries), whether the declaration STATES that property,
//! the SPELLING of the read (`Fn::GetAtt` in both its forms and the `${Logical.Attribute}` of
//! an `Fn::Sub`, "which is an `Fn::GetAtt` by another spelling") — and, as the controls, the
//! two properties of a parameter a read DOES answer, and a name the schema does not carry at
//! all, which is reported in the other sentence.
//!
//! The write-only set under test is `AWS::SSM::Parameter`'s, which
//! `state::template::write_only_properties` records from that type's schema: the description,
//! the allowed pattern and the tier all travel to `PutParameter` and are answered by no
//! attribute, while its `Type` and `Value` are the two properties a read of a parameter
//! reports.

use serde_json::{json, Value};

use crate::harness::{create_stack, settled_stack, xml_text, REGION};
use crate::update_rollback_recovery::ssm;
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// The logical id every template below declares its parameter under.
const LOGICAL_ID: &str = "Param";

/// The type whose write-only set the rows are about.
const PARAMETER_TYPE: &str = "AWS::SSM::Parameter";

/// How CloudFormation reports a read of a property the schema marks write-only, and how it
/// reports one of a name the schema does not carry at all. Written out here rather than read
/// off the emulator's own formatters, so the assertions pin both wordings.
fn write_only_attribute(attribute: &str) -> String {
    format!("Attribute '{attribute}' does not exist.")
}
fn unsupported_attribute(attribute: &str) -> String {
    format!("Requested attribute {attribute} does not exist in schema for {PARAMETER_TYPE}")
}

/// What one row's output must do.
enum Expect {
    /// The read can never resolve: the deployment fails with the write-only sentence about
    /// this attribute.
    WriteOnly(&'static str),
    /// The read names no property of the schema at all, so the deployment fails with the
    /// schema sentence about it.
    NotInTheSchema(&'static str),
    /// The read resolves, and the output carries this value.
    Resolves(&'static str),
}

/// One row: the parameter's declared properties, the output's own value, and what the
/// deployment owes it.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// Whether the declaration states the three write-only properties beside the two required
    /// ones, so a row can show the read failing whether or not the template stated a value.
    states_write_only_properties: bool,
    output: fn() -> Value,
    expect: Expect,
}

/// The value every row's parameter carries, which is what a resolving read must answer.
const DECLARED_VALUE: &str = "the-declared-value";

fn rows() -> Vec<Row> {
    vec![
        Row {
            // The recorded shape of the defect.
            case: "the description, stated by the declaration",
            stack: "write-only-description",
            states_write_only_properties: true,
            output: || json!({"Read": {"Value": {"Fn::GetAtt": [LOGICAL_ID, "Description"]}}}),
            expect: Expect::WriteOnly("Description"),
        },
        Row {
            case: "the description, which the declaration does not state",
            stack: "write-only-absent-description",
            states_write_only_properties: false,
            output: || json!({"Read": {"Value": {"Fn::GetAtt": [LOGICAL_ID, "Description"]}}}),
            expect: Expect::WriteOnly("Description"),
        },
        Row {
            case: "the allowed pattern, in the dotted single-argument form",
            stack: "write-only-allowed-pattern",
            states_write_only_properties: true,
            output: || {
                json!({"Read": {"Value": {"Fn::GetAtt": format!("{LOGICAL_ID}.AllowedPattern")}}})
            },
            expect: Expect::WriteOnly("AllowedPattern"),
        },
        Row {
            case: "the tier, read through an Fn::Sub",
            stack: "write-only-tier",
            states_write_only_properties: true,
            output: || {
                json!({"Read": {"Value": {"Fn::Sub": format!("tier ${{{LOGICAL_ID}.Tier}}")}}})
            },
            expect: Expect::WriteOnly("Tier"),
        },
        Row {
            case: "a name the schema does not carry at all",
            stack: "write-only-unknown-name",
            states_write_only_properties: true,
            output: || json!({"Read": {"Value": {"Fn::GetAtt": [LOGICAL_ID, "NoSuchAttr"]}}}),
            expect: Expect::NotInTheSchema("NoSuchAttr"),
        },
        Row {
            case: "the value a read of the parameter answers",
            stack: "write-only-published-value",
            states_write_only_properties: true,
            output: || json!({"Read": {"Value": {"Fn::GetAtt": [LOGICAL_ID, "Value"]}}}),
            expect: Expect::Resolves(DECLARED_VALUE),
        },
        Row {
            case: "the type a read of the parameter answers",
            stack: "write-only-published-type",
            states_write_only_properties: true,
            output: || json!({"Read": {"Value": {"Fn::GetAtt": [LOGICAL_ID, "Type"]}}}),
            expect: Expect::Resolves("String"),
        },
    ]
}

/// The template one row deploys: one parameter under a name of the row's own, and the row's
/// output.
fn template(row: &Row) -> String {
    let mut properties = serde_json::Map::new();
    properties.insert("Name".to_string(), json!(format!("/{}/param", row.stack)));
    properties.insert("Type".to_string(), json!("String"));
    properties.insert("Value".to_string(), json!(DECLARED_VALUE));
    if row.states_write_only_properties {
        properties.insert("Description".to_string(), json!("what the parameter holds"));
        properties.insert("AllowedPattern".to_string(), json!(".*"));
        properties.insert("Tier".to_string(), json!("Standard"));
    }
    json!({
        "Resources": {LOGICAL_ID: {"Type": PARAMETER_TYPE, "Properties": properties}},
        "Outputs": (row.output)(),
    })
    .to_string()
}

#[tokio::test]
async fn a_read_of_a_write_only_property_can_never_resolve() {
    for row in rows() {
        let case = row.case;
        let (router, _engine) = crate::harness::router_with_engine();
        let (code, created) = create_stack(&router, row.stack, &template(&row), &[]).await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack must answer 200 — the template is one CloudFormation \
             deploys — got {code} {created}"
        );
        let described = settled_stack(case, &router, REGION, row.stack).await;
        let settled = xml_text(&described, "StackStatus").unwrap_or_default();
        let reason = xml_text(&described, "StackStatusReason").unwrap_or_default();
        match row.expect {
            Expect::WriteOnly(attribute) | Expect::NotInTheSchema(attribute) => {
                assert_eq!(
                    settled,
                    status::ROLLBACK_COMPLETE,
                    "case {case:?}: expected the stack to roll back on the unresolvable read, \
                     got {settled:?} ({reason:?})"
                );
                let expected = match row.expect {
                    Expect::WriteOnly(_) => write_only_attribute(attribute),
                    _ => unsupported_attribute(attribute),
                };
                assert_eq!(
                    reason, expected,
                    "case {case:?}: expected CloudFormation's own sentence for the read, got \
                     {reason:?}"
                );
                // ...and the rollback took the parameter down again, so nothing the failed
                // deployment created is left in the service that owns it.
                let (code, held) = ssm(
                    &router,
                    "GetParameter",
                    &json!({"Name": format!("/{}/param", row.stack)}),
                )
                .await;
                assert_ne!(
                    code, 200,
                    "case {case:?}: the rollback must leave no parameter behind, got {held}"
                );
            }
            Expect::Resolves(value) => {
                assert_eq!(
                    settled,
                    status::CREATE_COMPLETE,
                    "case {case:?}: expected the stack to complete, got {settled:?} \
                     ({reason:?})"
                );
                let published: Vec<String> = crate::stack_outputs::wire_outputs(&described)
                    .into_iter()
                    .map(|output| output.value.unwrap_or_default())
                    .collect();
                assert_eq!(
                    published,
                    vec![value.to_string()],
                    "case {case:?}: expected the read to resolve to the parameter's own value, \
                     got {published:?}"
                );
            }
        }
    }
}
