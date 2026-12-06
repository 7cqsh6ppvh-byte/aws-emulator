// SPDX-License-Identifier: CC0-1.0

//! The VERDICT of a GUARD Hook: what evaluating its own CloudFormation Guard rule set over the
//! target of a stack operation says.
//!
//! ## The rule this module implements
//!
//! An `AWS::CloudFormation::GuardHook`'s handler is a RULE SET, not a function: "RuleLocation:
//! the S3 location of your Guard rules", and the Hook's verdict is what running those rules
//! over the target the invocation is about says — the target is COMPLIANT (the Hook completed
//! succeeded) or it is not (the Hook completed but failed validation). So an invocation here is
//! two steps: read the rule set from the Amazon S3 object the declaration addresses, and
//! evaluate it ([`rules`] is the language and the evaluation).
//!
//! Nothing here reads the rule text for what it might mean: a rule set that could not be read,
//! or an evaluation that could not be carried out, is a Hook that FAILED — "the Hook
//! encountered an error during execution" — and never one that passed.
//!
//! ## What the rules are evaluated OVER
//!
//! Guard rules for CloudFormation are written against the DOCUMENT a stack operation deploys —
//! `Resources.*[ Type == '...' ].Properties` — so that document is what each target is handed
//! as ([`data_document`]):
//!
//! * a STACK target is the processed template the operation deploys, as submitted
//!   ([`super::StackOperation::template`]), which is the document CloudFormation provisions
//!   from, read through the one reader of that format this service has
//!   ([`crate::state::template::document_within`], which reads both its JSON and its YAML
//!   spelling under the bounds that reader applies); for an operation whose template could not
//!   be read it is the declarations the deployment computed, framed as that template's
//!   `Resources` section;
//! * a RESOURCE target is the one resource the invocation is about, framed as the same
//!   section with that resource alone in it — the properties the owning service would be asked
//!   for.
//!
//! ## Bounds
//!
//! The rule set is an object a CLIENT staged, so at most [`MAX_RULE_SET_BYTES`] of it are read;
//! a larger object is a rule set this invocation did not evaluate, which is a Hook that FAILED
//! rather than one that passed. The reading and the evaluation of it are bounded in turn — in
//! tokens, in nesting, in steps and in the values one query may resolve to ([`rules`]) — and the
//! document it is evaluated over is bounded by the reader that produced it. What the evaluation
//! may leave on an event is bounded by the modelled `HookStatusReason`
//! ([`super::MAX_STATUS_REASON_CHARS`]), and the names it may report by [`MAX_REPORTED_RULES`].

use serde_json::{Map, Value};

use super::{bounded, hook_status, HookTarget, RuleSet, Verdict};

/// How many bytes of a Hook's rule set one invocation reads.
///
/// The object is a client's, and no quota on a Guard Hook's rule set is documented, so this is a
/// bound on what this emulator reads rather than a claim about the real service: a rule set is a
/// policy document, and this is far above any policy a Hook is configured with while being
/// small enough that reading and evaluating one cannot cost the host anything a request would
/// notice.
pub(super) const MAX_RULE_SET_BYTES: usize = 256 * 1024;

/// How many rule names a refusal reports, so one evaluation's report cannot size an event
/// beyond what the names say: the reason is bounded by the modelled member either way
/// ([`super::MAX_STATUS_REASON_CHARS`]), and a report naming more rules than this says the
/// same thing with the first of them.
const MAX_REPORTED_RULES: usize = 20;

/// What a Hook reports when its rule set could not be read at all — the Amazon S3 object was
/// refused, is larger than [`MAX_RULE_SET_BYTES`], or carries no text. A Hook with no rule set
/// evaluated nothing, which is [`hook_status::FAILED`].
const UNREADABLE_RULE_SET: &str = "The Hook's Guard rule set could not be read";

/// The verdict of evaluating `rules` over `target`.
///
/// The rule set is read from this emulator's own Amazon S3 through the same reader every other
/// provider resolves a staged object with ([`crate::state::provisioning::staged_object`]), and
/// then evaluated. Every outcome that is not an evaluation — a rule set that could not be read,
/// rules that could not be read as a rule set, an evaluation that spent its budget — is
/// [`hook_status::FAILED`], carrying what stopped it.
pub(super) async fn verdict(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    rules: &RuleSet,
    target: &HookTarget<'_>,
) -> Verdict {
    let Some(object) = crate::state::template_url::addressed_object(&rules.uri) else {
        return Verdict::reported(
            hook_status::FAILED,
            Some(UNREADABLE_RULE_SET.to_string()),
        );
    };
    let object = crate::state::template_url::Object {
        // "VersionId: the version of the S3 object that contains your Guard rules": a
        // declaration that pins one is evaluated against that version, and one that pins none
        // against the object as it stands.
        version: rules.version.clone().or(object.version),
        ..object
    };
    let rule_set =
        match super::super::staged_object::text(ctx, region, &object, MAX_RULE_SET_BYTES).await {
            Ok(text) => text,
            Err(failure) => {
                // WHAT the read answered, where Amazon S3 answered anything: a Hook whose rule
                // set was refused reports that refusal rather than a sentence of this
                // module's.
                let reported = super::super::staged_object::s3_exception(&failure)
                    .unwrap_or_else(|| UNREADABLE_RULE_SET.to_string());
                return Verdict::reported(hook_status::FAILED, Some(bounded(&reported)));
            }
        };
    evaluate(&rule_set, &data_document(target))
}

/// Evaluate `rule_set` over `data` and word the verdict its report states.
///
/// The evaluation is bounded work in this process ([`rules::evaluate`]): it reads the rule set
/// into the clauses it states and evaluates those over the document, spending a budget it cannot
/// exceed. A rule set it could not evaluate produces NO verdict about the target — that is the
/// Hook's own failure, carrying the diagnostic of what stopped it.
pub(super) fn evaluate(rule_set: &str, data: &Value) -> Verdict {
    match rules::evaluate(rule_set, data) {
        Ok(report) => {
            let mut failed = report.failed;
            failed.truncate(MAX_REPORTED_RULES);
            match failed.is_empty() {
                // Every rule the document was held to passed, or stated nothing about it: the
                // evaluation found nothing non-compliant, which is the target ADMITTED.
                true => Verdict::reported(hook_status::COMPLETE_SUCCEEDED, None),
                // "HOOK_COMPLETE_FAILED: the Hook completed but failed validation", carrying
                // the rules the evaluation reported.
                false => {
                    let reported = non_compliant(&failed);
                    Verdict {
                        status: hook_status::COMPLETE_FAILED,
                        event_reason: Some(bounded(&super::hook_failed_with(&reported))),
                        reason: Some(bounded(&reported)),
                    }
                }
            }
        }
        Err(diagnostic) => Verdict::reported(hook_status::FAILED, Some(bounded(&diagnostic))),
    }
}

/// What a Hook whose rule set REFUSED the target reports: the sentence a Guard Hook's
/// evaluation words for a non-compliant target, naming the rules it found the target
/// non-compliant against.
///
/// Recorded behaviour: the sentence is not in the Smithy model, and this is the message the
/// invocation reports — its fixed part verbatim, with the rule names the evaluation's own report
/// named as the only variable part. A report that named none carries only the fixed sentence
/// about the validation. It is what the invocation RESULT reports as its `HookStatusReason`; the
/// stack EVENT of the same invocation reports it inside the envelope CloudFormation writes a
/// failed Hook's message in ([`super::hook_failed_with`]).
fn non_compliant(rules: &[String]) -> String {
    match rules.is_empty() {
        true => format!("{TEMPLATE_FAILED}."),
        false => format!("{TEMPLATE_FAILED}: {}.", rules.join(", ")),
    }
}

/// The fixed part of that sentence: what a Guard Hook reports a non-compliant target as.
const TEMPLATE_FAILED: &str = "Template failed validation, the following rule(s) failed";

/// The DOCUMENT a rule set is evaluated over.
///
/// A stack target is the processed template the operation deploys, read through this service's
/// own reader of that format — so the rules see the document CloudFormation provisions from,
/// whichever spelling the client submitted it in. Every other target, and an operation whose
/// template that reader could not read, is framed as that same document's `Resources` section
/// ([`resources_document`]), which is what a Guard rule set for CloudFormation addresses.
pub(super) fn data_document(target: &HookTarget<'_>) -> Value {
    match target {
        HookTarget::Resource {
            resource,
            properties,
        } => resources_document(&[((*resource).clone(), (*properties).clone())]),
        HookTarget::Stack { template, declared } => template
            .and_then(|body| {
                crate::state::template::document_within(body, crate::state::TEMPLATE_MAX_BYTES)
            })
            .unwrap_or_else(|| {
                resources_document(
                    &declared
                        .iter()
                        .map(|resource| (resource.clone(), resource.properties.clone()))
                        .collect::<Vec<_>>(),
                )
            }),
    }
}

/// The `Resources` section a set of declarations makes up: one member per resource, under the
/// logical id the template names it by, carrying its `Type` and `Properties` — the two members
/// a Guard rule set addresses a template's resources through.
fn resources_document(declared: &[(crate::state::StoredResource, Value)]) -> Value {
    let mut resources = Map::new();
    for (resource, properties) in declared {
        resources.insert(
            resource.logical_id.clone(),
            ::serde_json::json!({
                "Type": resource.resource_type.clone(),
                "Properties": match properties {
                    Value::Null => Value::Object(Map::new()),
                    stated => stated.clone(),
                },
            }),
        );
    }
    let mut document = Map::new();
    document.insert("Resources".to_string(), Value::Object(resources));
    Value::Object(document)
}

mod rules;

#[cfg(test)]
mod tests;
