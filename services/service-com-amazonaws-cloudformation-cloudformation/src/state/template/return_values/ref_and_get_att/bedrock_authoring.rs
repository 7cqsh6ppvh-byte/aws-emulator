// SPDX-License-Identifier: CC0-1.0

//! What `Ref` returns for one of the Amazon Bedrock Agent AUTHORING resources a template
//! declares — a prompt of the prompt library, an immutable VERSION of one, a VERSION of a flow
//! and an ALIAS that points at one — and what `Fn::GetAtt` reads off it. One concern of
//! [`super`], carried here so that family's rows live together.
//!
//! Source for each row: Amazon Bedrock Agent's own build-time model, whose creates publish the
//! members a CloudFormation resource of that type returns and whose `@pattern`s fix the form of
//! every identifier and ARN — `PromptId` and `FlowAliasId` are ten alphanumeric characters,
//! a `NumericalVersion` is one to five digits, and `PromptArn` and `FlowAliasArn` nest each
//! identifier under the resource path its own pattern spells.
//!
//! Every value here is a STAND-IN. That service MINTS the `promptId` and the `flowAliasId` its
//! creates answer and NUMBERS each version it cuts, so what a reference is resolved against
//! until the create has answered is computed here and [`crate::state::provisioning`] then
//! re-points it — and the identity built around it — at what the create really answered
//! ([`crate::state::provisioner::bedrock_prompts`],
//! [`crate::state::provisioner::bedrock_flow_versions`]). The instants of that service's clock,
//! and the members a version FROZE from the resource it was cut from (a flow version's
//! definition, its execution role and its status), are its to report and reach the resource off
//! its create's own answer rather than being computed here — exactly as a flow's own status and
//! instants do.
//!
//! A VERSION is a resource OF the prompt or the flow it was cut from, and an ALIAS is a pointer
//! INTO one, so each of those three rows reads the parent off the declaration: a `Ref` to a
//! prompt or a flow of the same stack carries the ARN that service minted for it by the time
//! this is read. A declaration that names no parent yet names no version or alias either, so
//! the resource keeps the name the naming rules computed rather than an ARN with an empty
//! segment in it.

use super::*;

/// What `Ref` returns for a resource of one of these four types, and what `Fn::GetAtt` reads off
/// it.
///
/// `attributes` is the map the caller is building for the resource, so this adds to the one map
/// every row of the table adds to.
pub(super) fn row(
    declared: &DeclaredResource,
    name: &str,
    scope: &Scope<'_>,
    budget: &mut Budget,
    mut attributes: BTreeMap<String, String>,
) -> (String, BTreeMap<String, String>) {
    let region = scope.stack.region;
    let properties = &declared.properties;
    match declared.resource_type.as_str() {
        // The PROMPT of the prompt library. `Ref` returns the prompt ARN (the type's primary
        // identifier); `Fn::GetAtt` reads that ARN, the `Id` that service minted, the `Version`
        // the create opens the prompt in and the two instants it keeps. `CreatePrompt` takes the
        // prompt's NAME and answers the `id` it minted with the `prompt/<id>` ARN around it,
        // which no name CloudFormation decides satisfies, so both are stand-ins. The version a
        // created prompt carries is its working copy, from that operation's own contract: "When
        // you create a prompt, the version created is the DRAFT version".
        BEDROCK_PROMPT => {
            let id =
                service_assigned_label(BEDROCK_PROMPT_ID_SALT, name, BEDROCK_PROMPT_ID_DIGITS);
            let arn = ::emulator_server::emulator_arn(
                BEDROCK_ARN_NAMESPACE,
                region,
                &format!("{BEDROCK_PROMPT_PATH}/{id}"),
            );
            attributes.insert("Arn".to_string(), arn.clone());
            attributes.insert("Id".to_string(), id);
            attributes.insert(
                "Version".to_string(),
                BEDROCK_PROMPT_DRAFT_VERSION.to_string(),
            );
            (arn, attributes)
        }
        // The immutable VERSION of such a prompt. `Ref` returns the version's own ARN (the
        // type's primary identifier), which is the prompt's ARN with the number after it
        // (`PromptArn`: `prompt/<id>(:<version>)?`); `Fn::GetAtt` reads that ARN beside the
        // prompt's `Id` and the `Version` the cut was numbered with. The number is Amazon
        // Bedrock Agent's to allocate, so the value here is the one a FIRST cut carries
        // ([`BEDROCK_FIRST_NUMBERED_VERSION`]) and the identity built around it stands in until
        // `CreatePromptVersion` has answered.
        BEDROCK_PROMPT_VERSION => {
            let Some(prompt_arn) =
                declared_parent(properties, BEDROCK_PROMPT_ARN_PROPERTY, scope, budget)
            else {
                return (name.to_string(), attributes);
            };
            let arn = format!(
                "{prompt_arn}{BEDROCK_PROMPT_VERSION_SEPARATOR}{BEDROCK_FIRST_NUMBERED_VERSION}"
            );
            attributes.insert("Arn".to_string(), arn.clone());
            if let Some(prompt_id) = arn_resource_identifier(&prompt_arn) {
                attributes.insert("Id".to_string(), prompt_id);
            }
            attributes.insert(
                "Version".to_string(),
                BEDROCK_FIRST_NUMBERED_VERSION.to_string(),
            );
            (arn, attributes)
        }
        // The immutable VERSION of a flow. It carries no ARN of its own — `CreateFlowVersion`
        // answers the FLOW's `arn` beside the `version` it numbered — and `GetFlowVersion` and
        // `DeleteFlowVersion` address one by the flow and that number TOGETHER, so `Ref` returns
        // the pair those two make ([`bedrock_flow_version_identity`]) and `Fn::GetAtt` reads the
        // `Version` beside the flow's own `FlowId`. The number is that service's to allocate, so
        // it is the one a FIRST cut carries until the create has answered.
        BEDROCK_FLOW_VERSION => {
            let Some(flow_arn) =
                declared_parent(properties, BEDROCK_FLOW_ARN_PROPERTY, scope, budget)
            else {
                return (name.to_string(), attributes);
            };
            if let Some(flow_id) = arn_resource_identifier(&flow_arn) {
                attributes.insert("FlowId".to_string(), flow_id);
            }
            attributes.insert(
                "Version".to_string(),
                BEDROCK_FIRST_NUMBERED_VERSION.to_string(),
            );
            (
                bedrock_flow_version_identity(&flow_arn, BEDROCK_FIRST_NUMBERED_VERSION),
                attributes,
            )
        }
        // The ALIAS that points at one of those flow versions. `Ref` returns the alias ARN (the
        // type's primary identifier); `Fn::GetAtt` reads that ARN, the `Id` Amazon Bedrock Agent
        // minted for the alias and the flow's own `FlowId`. That service mints the id the same
        // way it mints a flow's, and the ARN nests it under the flow the alias belongs to
        // (`FlowAliasArn`: `flow/<flowId>/alias/<aliasId>`), so both are stand-ins re-pointed at
        // what `CreateFlowAlias` answered.
        // The ALIAS that points at one of those flow versions. `GetFlowAlias`, `UpdateFlowAlias`
        // and `DeleteFlowAlias` each address one by the `aliasIdentifier` and the
        // `flowIdentifier` together, so `Ref` returns the pair those two make
        // ([`bedrock_flow_alias_identity`]); `Fn::GetAtt` reads the alias ARN, the `Id` Amazon
        // Bedrock Agent minted for the alias and the flow's own `FlowId`. That service mints the
        // id the same way it mints a flow's, and the ARN nests it under the flow the alias
        // belongs to (`FlowAliasArn`: `flow/<flowId>/alias/<aliasId>`), so both are stand-ins
        // re-pointed at what `CreateFlowAlias` answered.
        BEDROCK_FLOW_ALIAS => {
            let Some(flow_arn) =
                declared_parent(properties, BEDROCK_FLOW_ARN_PROPERTY, scope, budget)
            else {
                return (name.to_string(), attributes);
            };
            let alias_id = service_assigned_label(
                BEDROCK_FLOW_ALIAS_ID_SALT,
                name,
                BEDROCK_FLOW_ALIAS_ID_DIGITS,
            );
            let arn = format!("{flow_arn}/{BEDROCK_FLOW_ALIAS_SEGMENT}/{alias_id}");
            attributes.insert("Arn".to_string(), arn.clone());
            if let Some(flow_id) = arn_resource_identifier(&flow_arn) {
                attributes.insert("FlowId".to_string(), flow_id);
            }
            attributes.insert("Id".to_string(), alias_id);
            (bedrock_flow_alias_identity(&arn, &flow_arn), attributes)
        }

        // No other type reaches this file: the table's own arm names these four.
        _ => (name.to_string(), attributes),
    }
}

/// The PARENT resource a version or an alias declares it belongs to, resolved through the
/// template's intrinsics; `None` where the declaration states none, or states it as something
/// that is not a non-empty scalar.
///
/// A reference to a prompt or a flow of the same stack carries the ARN Amazon Bedrock Agent
/// minted for it by the time this is read, the parent's own row being resolved first.
fn declared_parent(
    properties: &Value,
    property: &str,
    scope: &Scope<'_>,
    budget: &mut Budget,
) -> Option<String> {
    properties
        .get(property)
        .and_then(|value| text(value, scope, 0, budget))
        .filter(|stated| !stated.is_empty())
}

/// The identifier inside one of that service's ARNs: the last `/`-separated segment of the
/// resource path, with any `:<version>` suffix a prompt ARN carries dropped — which is the
/// `promptId` of a prompt ARN and the `flowId` of a flow ARN.
///
/// `None` for a value that carries no such segment, which is a parent the declaration stated as
/// something other than one of those ARNs: the id is then that service's to report, and it
/// reaches the resource off the create's own answer.
fn arn_resource_identifier(arn: &str) -> Option<String> {
    let (_, segment) = arn.rsplit_once('/')?;
    let identifier = segment
        .split_once(BEDROCK_PROMPT_VERSION_SEPARATOR)
        .map_or(segment, |(identifier, _)| identifier);
    (!identifier.is_empty()).then(|| identifier.to_string())
}
