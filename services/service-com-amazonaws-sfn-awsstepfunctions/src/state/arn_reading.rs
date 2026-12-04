// SPDX-License-Identifier: CC0-1.0

//! How an ARN of this service is READ, and what a refusal about one says.
//!
//! One concern, held in one file: every operation of this service that addresses a
//! resource addresses it by an ARN, and the ARN is read BEFORE anything is resolved from
//! it — so a syntactically wrong ARN, an ARN of another service, an ARN whose resource
//! path is not the path its resource type writes and an ARN of another region are each
//! the modelled `InvalidArn` rather than a resource that could not be found.
//!
//! The reading is in three layers, so no two operations can judge one ARN differently:
//!
//! * [`states_arn_fields`] reads the six fields and the service they name;
//! * [`resource_path`] states, ONCE, the path each of this service's resource types
//!   writes after it, and is what both the typed readers below and the whole-ARN screen
//!   ([`states_arn_syntax`], which the request boundary runs ahead of the modelled
//!   constraints for the member an operation addresses an EXECUTION by) judge a path by;
//! * [`arn_within_region`] asks the LAST question, whether the ARN belongs to the region
//!   the endpoint serves.
//!
//! Each `read_*` reader accepts the resource type its own operations address and answers
//! the parts of it they resolve; the messages a refusal carries are built here too, so
//! the wording of one diagnosis lives in one place.
//!
//! The readers for the two QUALIFIED forms of a state machine ARN (a version, an alias)
//! and for the taggable resources stay in [`super`] beside the records they resolve.

use super::*;

/// The prefix every ARN begins with, which is what tells a value that is an ARN — and
/// may therefore be diagnosed as a malformed one — from a value that is no ARN at all.
const ARN_PREFIX: &str = "arn:";

/// The message the modelled `InvalidArn` carries for `diagnosis`, the ARN component
/// that failed validation.
///
/// Step Functions wraps every ARN diagnosis in this envelope — `Invalid Arn:
/// '<diagnosis>'` — and the diagnosis is built from the request: `Invalid ARN
/// prefix: <value>` for text that does not begin with `arn:`, `Expected the ARN
/// <arn> to be within region (<region>).` for an ARN of another region. Every
/// refusal in this module goes through here, so one envelope serves every operation.
pub fn invalid_arn_message(diagnosis: String) -> String {
    format!("Invalid Arn: '{diagnosis}'")
}

/// What the modelled `InvalidArn` says about an ARN an operation needs a VERSION
/// qualifier on and which carries none.
///
/// RECORDED text: where the ARN is well formed but names the state machine itself
/// rather than one of its versions, the service does not state the generic ARN
/// diagnosis ([`invalid_arn_message`]) — it names the one thing the ARN is missing,
/// in a sentence of its own, followed by the ARN the request sent. The condition is
/// about the QUALIFIER rather than about the ARN's shape, which is why it is worded
/// here and not through the envelope every other ARN diagnosis is wrapped in.
pub fn missing_version_qualifier_message(arn: &str) -> String {
    format!("Arn missing version qualifier: {arn}")
}

/// What the modelled `InvalidArn` says about an ARN an operation needs UNQUALIFIED and
/// which carries a version or alias qualifier.
///
/// RECORDED text, and the counterpart of [`missing_version_qualifier_message`], worded
/// for the same reason and in the same place: the ARN is well formed, so what the
/// refusal names is the QUALIFIER SUFFIX the operation cannot take, followed by the ARN
/// the request sent, rather than the generic ARN diagnosis every other refusal about an
/// ARN's shape is wrapped in. An operation whose subject is the state machine itself —
/// the one record with a current revision to publish from — takes neither reference to
/// it, and the ARN is what is wrong with such a request rather than a resource it could
/// not find.
pub fn unexpected_qualifier_message(arn: &str) -> String {
    format!("State machine ARN must not have a qualifier suffix: {arn}")
}

/// What the modelled `InvalidArn` says about an ARN whose RESOURCE TYPE is not one
/// the operation reading it accepts.
///
/// RECORDED text (`sfn.express-sync-failure-returns-a-result-not-an-error-with-billing-details`
/// records `Invalid Arn: 'Resource type not valid in this context: express'` for a
/// synchronous Express execution ARN handed to `GetExecutionHistory`): the service
/// states that the type the ARN names is not valid HERE — it does not name the type
/// the operation wanted — and the one value in the sentence is that type, read off
/// the ARN the request carried. ONE construction, so every reader of an ARN in this
/// service words that refusal the same way, whichever resource type it accepts.
pub fn resource_type_not_valid_message(kind: &str) -> String {
    invalid_arn_message(format!("Resource type not valid in this context: {kind}"))
}

/// What the modelled `InvalidArn` says about an ARN whose RESOURCE PATH is not the
/// path the resource type it names carries.
///
/// RECORDED text (`describe-state-machine-for-execution-arn-length-bound#task#9`
/// records `Invalid Arn: 'Resource path not valid: <the submitted ARN>'` for an
/// `executionArn` whose resource names an execution path of one field): the service
/// states that the path is not valid and then the ARN the request sent, reproduced
/// whole, and says nothing about which field of it was missing. ONE construction, so
/// every reader of an ARN in this service words that refusal the same way, whichever
/// resource type's path it was reading.
pub fn resource_path_not_valid_message(arn: &str) -> String {
    invalid_arn_message(format!("Resource path not valid: {arn}"))
}

/// The REGION field and the resource portion of `arn`, which must be the ARN of a
/// resource of THIS service, or the message the modelled `InvalidArn` carries.
///
/// Step Functions validates an ARN BEFORE it looks the resource up, so a
/// syntactically wrong ARN, an ARN of another service and an ARN of another region
/// are each the client ARN error rather than a resource that could not be found. An
/// ARN is six colon-delimited fields, the last of which carries the colons of the
/// resource itself; the checks run in the order the fields are written, so the
/// diagnosis names the FIRST component that failed.
///
/// The ARN's own SYNTAX is judged here and its REGION is not
/// ([`arn_within_region`]), because the service screens the shape of the resource
/// path — whether the ARN names a resource at all — before it asks whether that
/// resource would belong to this endpoint: the recorded refusal for an ARN that is
/// wrong in both is the path one.
///
/// The account field is deliberately not checked: no operation here is scoped by
/// account, and the emulator serves one account.
pub(super) fn states_arn_fields(arn: &str) -> Result<(&str, &str), String> {
    let Some(fields) = arn.strip_prefix(ARN_PREFIX) else {
        return Err(invalid_arn_message(format!("Invalid ARN prefix: {arn}")));
    };
    // A field the ARN stops short of reads as empty, so the checks below judge the
    // fields in the order they are written and the resource's own presence last.
    let mut fields = fields.splitn(5, ':');
    let partition = fields.next().unwrap_or_default();
    let service = fields.next().unwrap_or_default();
    let region = fields.next().unwrap_or_default();
    let _account = fields.next().unwrap_or_default();
    let resource = fields.next();
    if partition.is_empty() {
        return Err(invalid_arn_message(format!("Invalid ARN partition: {arn}")));
    }
    if service != ARN_SERVICE {
        return Err(invalid_arn_message(format!(
            "Invalid ARN service: {service}, expected {ARN_SERVICE}"
        )));
    }
    let resource = resource.ok_or_else(|| {
        invalid_arn_message(format!(
            "Invalid ARN: expected 6 colon-delimited fields in {arn}"
        ))
    })?;
    Ok((region, resource))
}

/// `Ok` when the `region` field of `arn` is the region the endpoint serves, else the
/// message the modelled `InvalidArn` carries.
///
/// A regional endpoint serves only its own region's resources: an ARN naming another
/// region is a defect in the REQUEST, not a resource that is absent here. It is the
/// LAST thing asked about an ARN, after everything about its shape
/// ([`states_arn_fields`], [`resource_path`]).
pub(super) fn arn_within_region(arn: &str, region: &str, endpoint_region: &str) -> Result<(), String> {
    match region == endpoint_region {
        true => Ok(()),
        false => Err(invalid_arn_message(format!(
            "Expected the ARN {arn} to be within region ({endpoint_region})."
        ))),
    }
}

/// `Ok` when the resource portion `resource` of `arn` carries the path the resource
/// type it names is addressed by, else the message the modelled `InvalidArn` carries.
///
/// ONE statement of how many fields each of this service's resource types writes after
/// it, read both by the readers that accept one type ([`read_execution_arn`] and its
/// siblings) and by the whole-ARN screen every operation's boundary runs
/// ([`states_arn_syntax`]), so the two cannot judge one ARN differently. Each count is
/// the form the ARN is MINTED in: a state machine's name, with an optional version or
/// alias qualifier after it ([`state_machine_arn`]); an execution's state machine and
/// its own name ([`execution_arn`]); an Express run's state machine, name and run id
/// ([`express_execution_arn`]); an activity's name; and a Map Run's labeled state
/// machine and its id ([`map_run_arn`]). No field may be empty: an ARN that writes the
/// colon and nothing after it names no resource.
///
/// A resource type this service mints none of is not judged here — WHICH types an
/// operation accepts is that operation's own reading
/// ([`resource_type_not_valid_message`]) — so nothing is claimed about an ARN whose
/// type is none of these.
pub(super) fn resource_path(arn: &str, resource: &str) -> Result<(), String> {
    let (kind, path) = resource.split_once(':').unwrap_or((resource, ""));
    let fields: Vec<&str> = match path.is_empty() {
        true => Vec::new(),
        false => path.split(':').collect(),
    };
    let written = match kind {
        STATE_MACHINE_RESOURCE => matches!(fields.len(), 1 | 2),
        EXECUTION_RESOURCE => fields.len() == 2,
        EXPRESS_EXECUTION_RESOURCE => fields.len() == 3,
        ACTIVITY_RESOURCE => fields.len() == 1,
        MAP_RUN_RESOURCE => matches!(fields.len(), 1 | 2),
        _ => return Ok(()),
    };
    match written && fields.iter().all(|field| !field.is_empty()) {
        true => Ok(()),
        false => Err(resource_path_not_valid_message(arn)),
    }
}

/// Why `arn` is not a well-formed ARN of this service, whatever resource of it the ARN
/// names; `None` for one that is, and `None` for a value that is no ARN at all.
///
/// The whole-ARN screen: the same checks on the ARN's SHAPE the typed readers run, over
/// the resource type the ARN itself names rather than over the one an operation expects.
/// It is what lets that shape be screened where a request is refused before any handler
/// runs, so a value in the member an operation addresses an EXECUTION by that is both
/// outside a modelled bound and MALFORMED AS AN ARN is reported as the ARN defect — which
/// is the order the service screens those two in for that member
/// ([`crate::service::arn_syntax`] states WHICH member the boundary reads this way, and
/// cites the recordings on both sides of that split).
///
/// A value carrying no ARN PREFIX is deliberately not screened here: there is no ARN to
/// diagnose, so what is wrong with such a value is its own bound. RECORDED
/// (`describe-map-run-arn-length-bounds#task#2`, `states-delete-state-machine-arn-length-bounds#task#6`
/// and `states-delete-state-machine-version-arn-length-bounds#task#5` answer an over-long
/// value carrying no `arn:` prefix with the `@length` clause, while
/// `describe-state-machine-for-execution-arn-length-bound#task#9` answers an over-long
/// value that IS an ARN whose resource path names no execution with the ARN diagnosis).
/// Inside its bound such a value still reaches the handler, whose own reader states the
/// prefix diagnosis ([`states_arn_fields`]).
///
/// The EMPTY value is the one exception, and for the same reason: it carries no text to
/// measure either, so the only thing a refusal can state about it is the ARN it is not —
/// which is the prefix diagnosis [`states_arn_fields`] states for it, read here so the
/// request boundary and the handler answer one empty ARN alike (RECORDED:
/// `describe-execution-arn-length-bounds` answers an empty `executionArn` with
/// `InvalidArn`, "Invalid Arn: 'Invalid ARN prefix: '", rather than with the clause about
/// its modelled minimum, while the three fixtures above answer an empty value of the other
/// ARN members with the clause about THEIR modelled minimum — which is the same split
/// over WHICH member the boundary screens, not a second reading of one value).
///
/// The ARN's REGION is deliberately not part of it: RECORDED
/// (`describe-state-machine-for-execution-arn-length-bound#task#8` answers an
/// over-long, well-shaped `executionArn` of ANOTHER region with the `@length` clause,
/// while `#task#9` answers an over-long one whose resource path names no execution with
/// the ARN diagnosis), so what the service screens ahead of the bound is the shape and
/// the region stays the reader's own question ([`arn_within_region`]), asked once the
/// request has reached the handler.
pub fn states_arn_syntax(arn: &str) -> Option<String> {
    if !arn.is_empty() && !arn.starts_with(ARN_PREFIX) {
        return None;
    }
    let (_region, resource) = match states_arn_fields(arn) {
        Ok(fields) => fields,
        Err(message) => return Some(message),
    };
    resource_path(arn, resource).err()
}

/// The state machine `name[/label][:qualifier]` the remaining resource fields name,
/// shared by the readers that accept a state machine ARN.
///
/// Infallible: that the path a `stateMachine` ARN writes is a non-empty name, optionally
/// followed by one non-empty qualifier, is judged before this reads it
/// ([`resource_path`]), so there is nothing left here to refuse.
pub(super) fn state_machine_resource<'a>(
    parts: &mut impl Iterator<Item = &'a str>,
) -> StateMachineArn {
    StateMachineArn {
        name: parts.next().unwrap_or_default().to_string(),
        qualifier: parts.next().map(str::to_string),
    }
}

/// The state machine `arn` names, read as an ARN of this service in
/// `endpoint_region`, or the message the modelled `InvalidArn` carries.
pub fn read_state_machine_arn(arn: &str, endpoint_region: &str) -> Result<StateMachineArn, String> {
    let (region, resource) = states_arn_fields(arn)?;
    let mut parts = resource.splitn(3, ':');
    let kind = parts.next().unwrap_or_default();
    if kind != STATE_MACHINE_RESOURCE {
        return Err(resource_type_not_valid_message(kind));
    }
    resource_path(arn, resource)?;
    let parsed = state_machine_resource(&mut parts);
    arn_within_region(arn, region, endpoint_region)?;
    Ok(parsed)
}

/// The `(stateMachineName, executionName)` `arn` names, read as an execution ARN of
/// this service in `endpoint_region`, or the message the modelled `InvalidArn`
/// carries.
///
/// Both forms an execution of this service is named by are read: the `execution` ARN a
/// STANDARD execution carries ([`execution_arn`]), and the `express` ARN an EXPRESS one
/// carries ([`EXPRESS_EXECUTION_RESOURCE`]) when it is a Map Run's CHILD workflow
/// execution — "executions of an `EXPRESS` state machine aren't supported by
/// `DescribeExecution` unless a Map Run dispatched them", and a child's ARN is the one
/// that carries the `Map` state's label beside the state machine's name
/// ([`child_execution_arn`]). An `express` ARN carrying no label names a run of the
/// state machine itself — what a synchronous start answers — which no execution read of
/// this service serves, so the resource type is what is wrong with such a request.
pub fn read_execution_arn(arn: &str, endpoint_region: &str) -> Result<(String, String), String> {
    let (region, resource) = states_arn_fields(arn)?;
    let mut parts = resource.splitn(4, ':');
    let kind = parts.next().unwrap_or_default();
    let express = match kind {
        EXECUTION_RESOURCE => false,
        EXPRESS_EXECUTION_RESOURCE => true,
        other => return Err(resource_type_not_valid_message(other)),
    };
    let state_machine = parts.next().unwrap_or_default().to_string();
    // The resource TYPE is judged before the path it writes: an `express` ARN that names
    // no child workflow execution is refused for its type whatever it writes after it.
    // A child's ARN carries the `Map` state's label after the state machine's name, which
    // is what a LABELED ARN is ([`StateMachineArn::label`]).
    if express && !state_machine.contains('/') {
        return Err(resource_type_not_valid_message(kind));
    }
    resource_path(arn, resource)?;
    let execution = parts.next().unwrap_or_default().to_string();
    arn_within_region(arn, region, endpoint_region)?;
    Ok((state_machine, execution))
}

/// Reads `arn` as a Map Run ARN of this service in `endpoint_region`, answering the
/// message the modelled `InvalidArn` carries when it is not one.
///
/// A Map Run ARN is `mapRun:<stateMachineName>/<label>:<id>` ([`map_run_arn`]), so
/// only its resource type and the path that type writes are judged here: the ARN names
/// one record in the store, which the caller looks up by the whole ARN.
pub fn read_map_run_arn(arn: &str, endpoint_region: &str) -> Result<(), String> {
    let (region, resource) = states_arn_fields(arn)?;
    let kind = resource.split(':').next().unwrap_or_default();
    if kind != MAP_RUN_RESOURCE {
        return Err(resource_type_not_valid_message(kind));
    }
    resource_path(arn, resource)?;
    arn_within_region(arn, region, endpoint_region)
}
