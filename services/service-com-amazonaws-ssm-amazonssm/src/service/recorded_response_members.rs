// SPDX-License-Identifier: CC0-1.0

//! The response members the live Systems Manager wire renders that this checkout's Smithy
//! model does not declare.
//!
//! # The gap this closes
//!
//! The model a service crate is generated from is a SNAPSHOT of the API, and the live wire
//! has moved past it in two places, both on an object inside a LIST a read reports:
//!
//! * every `StepExecution` the Automation reads render carries `IsStepBlocked`, while the
//!   model snapshot declares no such member
//!   (`smithy_query(query="shape",shape="StepExecution")` lists `StepName` …
//!   `ParentStepDetails` and no `IsStepBlocked`);
//! * every `OpsItemSummary` the OpsItem query renders carries `OpsItemArn`, while the
//!   snapshot declares no such member
//!   (`smithy_query(query="shape",shape="OpsItemSummary")` lists `CreatedBy` …
//!   `PlannedEndTime` and no `OpsItemArn`), so a client that reads an OpsItem's ARN off a
//!   LISTING — the address every OpsItem operation taking an `OpsItemArn` is called with —
//!   finds nothing at all.
//!
//! A member the model does not declare cannot be a field of a generated shape, so it cannot
//! be written from a handler or from the shape's own projection
//! (`crate::state::automation::StepExecutionRecord::to_step_execution`,
//! `crate::state::ops_items::OpsItemRecord::to_summary`). It is written HERE instead, at the
//! one seam this service renders an operation's answer through ([`crate::service`]'s
//! per-operation wrapper), over the body the framework's own schema serializer just wrote.
//!
//! Nothing here invents a value:
//!
//! * a step execution is BLOCKED when the automation cannot run it — the step of a branch
//!   the automation did not take, which this emulator's walk never enters at all
//!   ([`crate::state::automation`] walks the one path the runbook's `nextStep` and
//!   `onFailure` members lay out) — so no step execution this service reports is blocked,
//!   and the member says so for every one of them;
//! * an OpsItem's ARN is its id at the Region the call was addressed to, from the one
//!   statement of that form ([`crate::state::ops_items::ops_item_arn`], which the create and
//!   the single-OpsItem read spell their ARN with too), over the id the summary the
//!   serializer just wrote carries — so the ARN a listing reports is the ARN that OpsItem is
//!   read back by, and a summary carrying no id is left exactly as it was.
//!
//! The body is read and written back as JSON (a member the model does not declare cannot be
//! written through the schema serializer), value by value through `serde_json`'s RAW values,
//! so every value the renderer wrote is written back byte for byte — a timestamp's own
//! digits above all, which no re-rendering of a number may touch. What does change is the
//! order of the members of each object that is rewritten, which carries no meaning on this
//! protocol.
//!
//! What one call does is bounded by the body the renderer just wrote: the objects it holds
//! are the steps of one runbook (`crate::state::automation::runbook::MAX_RUNBOOK_STEPS`) or
//! one page of step executions
//! (`crate::state::automation::MAX_STEP_EXECUTION_PAGE_SIZE`) or one page of OpsItems
//! (`crate::state::ops_item_queries::MAX_OPS_ITEM_PAGE_SIZE`), each read once, and nothing here
//! reads a size out of the request.
//!
//! REMOVE A ROW when the model is refreshed to a snapshot that declares its member: the
//! projection then carries it as a field like every other, and `tests/all/automation_stop.rs`
//! and `tests/all/opscenter_refusal_wording.rs` pin the wire form either way.

use ::std::collections::BTreeMap;

use ::aws_smithy_runtime_api::http::Response as RtResponse;
use ::aws_smithy_types::body::SdkBody;
use ::serde_json::value::RawValue;

/// The member every step execution the live wire renders carries, and this checkout's model
/// does not declare.
const IS_STEP_BLOCKED: &str = "IsStepBlocked";

/// What the member says of every step execution this service reports: nothing here blocks a
/// step.
const NOT_BLOCKED: &str = "false";

/// The member every OpsItem summary the live wire renders carries, and this checkout's model
/// does not declare.
const OPS_ITEM_ARN: &str = "OpsItemArn";

/// The member of a summary the ARN is built from, as the model declares it
/// (`smithy_query(query="shape",shape="OpsItemSummary",member="OpsItemId")`).
const OPS_ITEM_ID: &str = "OpsItemId";

/// One JSON object, each of its members still the bytes it was read as.
type RawObject<'b> = BTreeMap<String, &'b RawValue>;

/// WHICH member a row writes onto each object of its list, and what that member says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Undeclared {
    /// `IsStepBlocked` on a step execution.
    StepBlocked,
    /// `OpsItemArn` on an OpsItem summary.
    OpsItemArn,
}

impl Undeclared {
    /// The member this row writes.
    fn member(self) -> &'static str {
        match self {
            Self::StepBlocked => IS_STEP_BLOCKED,
            Self::OpsItemArn => OPS_ITEM_ARN,
        }
    }

    /// The member's value for the object `held`, as the JSON bytes it is written as, or
    /// `None` when this row has nothing to say about that object — which for an ARN is an
    /// object carrying no OpsItem id to build one from.
    ///
    /// Read off the object's own bytes rather than off a parsed one, so the value is OWNED
    /// and outlives the rewritten object that borrows it.
    fn value(self, held: &RawValue, region: &str) -> Option<Vec<u8>> {
        match self {
            Self::StepBlocked => Some(NOT_BLOCKED.as_bytes().to_vec()),
            Self::OpsItemArn => {
                let object: RawObject = ::serde_json::from_str(held.get()).ok()?;
                let id: String = ::serde_json::from_str(object.get(OPS_ITEM_ID)?.get()).ok()?;
                let arn = crate::state::ops_items::ops_item_arn(region, &id);
                ::serde_json::to_vec(&arn).ok()
            }
        }
    }
}

/// Where each operation that reports such a list carries it in its success body — the member
/// path from the body's root down to the list — and which member every object in it carries.
///
/// One row per operation whose OUTPUT projects the shape
/// (`smithy_query(query="operation",operation="GetAutomationExecution,DescribeAutomationStepExecutions,DescribeOpsItems")`),
/// so the member is on every object of that kind this service reports rather than on the ones
/// one read happens to go through.
const UNDECLARED_LIST_MEMBERS: &[(&str, &[&str], Undeclared)] = &[
    (
        "GetAutomationExecution",
        &["AutomationExecution", "StepExecutions"],
        Undeclared::StepBlocked,
    ),
    (
        "DescribeAutomationStepExecutions",
        &["StepExecutions"],
        Undeclared::StepBlocked,
    ),
    (
        "DescribeOpsItems",
        &["OpsItemSummaries"],
        Undeclared::OpsItemArn,
    ),
];

/// `body` as this service sends it for `operation`, called at `region` — every object of the
/// list a row names carrying the member the live wire renders — or `None` when this rule owns
/// nothing about it: another operation's body, a body that is not a JSON object, or one that
/// carries no object to write the member on.
#[must_use]
pub(super) fn served_success_body(operation: &str, region: &str, body: &[u8]) -> Option<Vec<u8>> {
    let (_, path, member) = UNDECLARED_LIST_MEMBERS
        .iter()
        .find(|(named, _, _)| *named == operation)?;
    serving_object(body, path, *member, region)
}

/// The JSON object `body` with the list `path` names rewritten ([`serving_list`]), or `None`
/// when it holds no such list to rewrite.
///
/// The path is walked one member at a time, each enclosing object read as raw members so
/// only the one the list sits behind is written anew.
fn serving_object(
    body: &[u8],
    path: &[&str],
    member: Undeclared,
    region: &str,
) -> Option<Vec<u8>> {
    let mut object: RawObject = ::serde_json::from_slice(body).ok()?;
    let (named, enclosed) = path.split_first()?;
    let held = object.get(*named)?.get().as_bytes();
    let served = if enclosed.is_empty() {
        serving_list(held, member, region)?
    } else {
        serving_object(held, enclosed, member, region)?
    };
    let served = raw(&served)?;
    object.insert((*named).to_string(), served);
    ::serde_json::to_vec(&object).ok()
}

/// The JSON list `objects` with `member` written onto every object in it, or `None` when
/// every one of them already carries it or none of them can answer for it.
fn serving_list(objects: &[u8], member: Undeclared, region: &str) -> Option<Vec<u8>> {
    let read: Vec<&RawValue> = ::serde_json::from_slice(objects).ok()?;
    let name = member.member();
    let mut written = false;
    // Each object's own rewritten bytes, kept alive while the list that borrows them is
    // written.
    let mut rewritten: Vec<Vec<u8>> = Vec::with_capacity(read.len());
    for held in read {
        // Declared BEFORE the object that borrows it, so the written value outlives it.
        let value = member.value(held, region);
        let mut object: RawObject = ::serde_json::from_str(held.get()).ok()?;
        if let Some(value) = &value {
            if !object.contains_key(name) {
                object.insert(name.to_string(), raw(value)?);
                written = true;
            }
        }
        rewritten.push(::serde_json::to_vec(&object).ok()?);
    }
    if !written {
        return None;
    }
    let listed: Vec<&RawValue> = rewritten
        .iter()
        .map(|object| raw(object))
        .collect::<Option<Vec<_>>>()?;
    ::serde_json::to_vec(&listed).ok()
}

/// `bytes` as one raw JSON value, or `None` when they are not one.
fn raw(bytes: &[u8]) -> Option<&RawValue> {
    let text = ::std::str::from_utf8(bytes).ok()?;
    ::serde_json::from_str(text).ok()
}

/// `resp` as this service answers `operation` at `region`: a success whose listed objects
/// carry the member the live wire renders ([`served_success_body`]).
///
/// A response this rule owns nothing about is returned untouched — status, headers and every
/// byte of the body exactly as the renderer wrote them. A failure is one of those: its body
/// carries no such object, and this service's refusal wording is [`super::refusal`]'s.
#[must_use]
pub(super) fn with_served_success_body(
    operation: &str,
    region: &str,
    resp: RtResponse,
) -> RtResponse {
    if !resp.status().is_success() {
        return resp;
    }
    let rewritten = {
        // A success body of this protocol is built in memory by its renderer, so the bytes
        // are readable here; a streamed body carries no member list and is left alone.
        let Some(bytes) = resp.body().bytes() else {
            return resp;
        };
        match served_success_body(operation, region, bytes) {
            Some(rewritten) => rewritten,
            None => return resp,
        }
    };
    with_body(resp, rewritten)
}

/// `resp` carrying `body` instead of the bytes its renderer wrote, with a `content-length`
/// the renderer advertised corrected to describe it.
#[must_use]
fn with_body(mut resp: RtResponse, body: Vec<u8>) -> RtResponse {
    // Only a renderer that advertised a length needs it corrected; the framework's renderers
    // set `content-type` alone and leave framing to the transport.
    if resp.headers().get("content-length").is_some() {
        let length = body.len().to_string();
        // A decimal length is always a valid header value, so this cannot fail today; if it
        // ever did, the header is REMOVED rather than left describing the body before the
        // rewrite, so the two can never disagree.
        if resp
            .headers_mut()
            .try_insert("content-length", length)
            .is_err()
        {
            resp.headers_mut().remove("content-length");
        }
    }
    *resp.body_mut() = SdkBody::from(body);
    resp
}

#[cfg(test)]
mod tests {
    //! The rewriting rule, driven on bodies built by hand. The wire behaviour it adds up to
    //! — which operations carry which member, on which reads — is
    //! `tests/all/automation_stop.rs` and `tests/all/opscenter_refusal_wording.rs`.

    use super::*;
    use ::serde_json::Value;

    /// The Region a call is addressed to in these rows.
    const REGION: &str = "us-west-2";

    /// A response of `status` carrying `body`, with the length its renderer advertised.
    fn response(status: u16, body: &str) -> RtResponse {
        let mut resp = RtResponse::new(
            ::aws_smithy_runtime_api::http::StatusCode::try_from(status)
                .expect("a valid status"),
            SdkBody::from(body),
        );
        resp.headers_mut()
            .insert("content-length", body.len().to_string());
        resp
    }

    /// Every step execution of the body is answered with the member, whichever operation
    /// reported it and however many steps it holds. The rows differ along the operation, the
    /// depth the list sits at and the number of step executions in it.
    #[test]
    fn every_step_execution_a_read_reports_carries_the_served_member() {
        let rows: &[(&str, &str, &str, usize)] = &[
            (
                "one step of an execution read",
                "GetAutomationExecution",
                r#"{"AutomationExecution":{"StepExecutions":[{"StepName":"wait"}]}}"#,
                1,
            ),
            (
                "three steps of an execution read",
                "GetAutomationExecution",
                r#"{"AutomationExecution":{"StepExecutions":[{"StepName":"a"},{"StepName":"b"},
                   {"StepName":"c"}]}}"#,
                3,
            ),
            (
                "a page of the step report",
                "DescribeAutomationStepExecutions",
                r#"{"StepExecutions":[{"StepName":"a"},{"StepName":"b"}],"NextToken":"t"}"#,
                2,
            ),
        ];

        for (case, operation, body, expected) in rows {
            let rewritten = served_success_body(operation, REGION, body.as_bytes())
                .unwrap_or_else(|| panic!("case {case:?}: expected a rewritten body"));
            let document: Value =
                ::serde_json::from_slice(&rewritten).expect("the rewritten body is JSON");
            let steps = match *operation {
                "GetAutomationExecution" => &document["AutomationExecution"]["StepExecutions"],
                _ => &document["StepExecutions"],
            }
            .as_array()
            .cloned()
            .unwrap_or_default();
            assert_eq!(
                steps.len(),
                *expected,
                "case {case:?}: expected every step kept, got {document}"
            );
            for step in &steps {
                assert_eq!(
                    step[IS_STEP_BLOCKED],
                    Value::Bool(false),
                    "case {case:?}: expected the served member on every step, got {document}"
                );
            }
        }
    }

    /// Every OpsItem summary of a query is answered with the ARN its id names, at the Region
    /// the call was addressed to. The rows differ along the number of summaries, the Region
    /// and the id each summary carries.
    #[test]
    fn every_ops_item_summary_a_query_reports_carries_its_arn() {
        // (case, the Region the call was addressed to, the body the renderer wrote, the ids
        // the summaries carry)
        let rows: &[(&str, &str, &str, &[&str])] = &[
            (
                "one summary",
                REGION,
                r#"{"OpsItemSummaries":[{"OpsItemId":"oi-0123456789ab"}]}"#,
                &["oi-0123456789ab"],
            ),
            (
                "three summaries at another Region",
                "eu-central-1",
                r#"{"OpsItemSummaries":[{"OpsItemId":"oi-00000000000a"},
                   {"OpsItemId":"oi-00000000000b"},{"OpsItemId":"oi-00000000000c"}],
                   "NextToken":"t"}"#,
                &[
                    "oi-00000000000a",
                    "oi-00000000000b",
                    "oi-00000000000c",
                ],
            ),
        ];

        for (case, region, body, ids) in rows {
            let rewritten = served_success_body("DescribeOpsItems", region, body.as_bytes())
                .unwrap_or_else(|| panic!("case {case:?}: expected a rewritten body"));
            let document: Value =
                ::serde_json::from_slice(&rewritten).expect("the rewritten body is JSON");
            let summaries = document["OpsItemSummaries"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            assert_eq!(
                summaries.len(),
                ids.len(),
                "case {case:?}: expected every summary kept, got {document}"
            );
            for (summary, id) in summaries.iter().zip(ids.iter()) {
                let expected = crate::state::ops_items::ops_item_arn(region, id);
                assert_eq!(
                    summary[OPS_ITEM_ARN].as_str(),
                    Some(expected.as_str()),
                    "case {case:?}: expected the ARN of {id}, got {document}"
                );
            }
        }
    }

    /// Nothing to rewrite: another operation's body, a body holding no listed object, one
    /// that already carries the member, one whose object cannot answer for it, a failure, and
    /// a body that is not JSON at all.
    #[test]
    fn a_body_this_rule_does_not_own_is_left_alone() {
        for (case, status, operation, body) in [
            (
                "another operation",
                200,
                "StartAutomationExecution",
                r#"{"AutomationExecutionId":"x"}"#,
            ),
            (
                "an execution with no steps reported",
                200,
                "GetAutomationExecution",
                r#"{"AutomationExecution":{"AutomationExecutionStatus":"Pending"}}"#,
            ),
            (
                "already served",
                200,
                "DescribeAutomationStepExecutions",
                r#"{"StepExecutions":[{"IsStepBlocked":false}]}"#,
            ),
            (
                "an OpsItem query with no summaries reported",
                200,
                "DescribeOpsItems",
                r#"{"NextToken":"t"}"#,
            ),
            (
                "a summary already carrying its ARN",
                200,
                "DescribeOpsItems",
                r#"{"OpsItemSummaries":[{"OpsItemArn":"arn:aws:ssm:us-west-2:000000000000:opsitem/oi-0123456789ab"}]}"#,
            ),
            (
                "a summary carrying no id to build one from",
                200,
                "DescribeOpsItems",
                r#"{"OpsItemSummaries":[{"Title":"nothing to address"}]}"#,
            ),
            (
                "a refusal",
                400,
                "GetAutomationExecution",
                r#"{"__type":"AutomationExecutionNotFoundException"}"#,
            ),
            ("not JSON", 200, "GetAutomationExecution", "<Error/>"),
        ] {
            let answered =
                with_served_success_body(operation, REGION, response(status, body));
            assert_eq!(
                answered.body().bytes().expect("bytes"),
                body.as_bytes(),
                "case {case:?}: the body must be byte-identical"
            );
            assert_eq!(
                answered.headers().get("content-length"),
                Some(body.len().to_string().as_str()),
                "case {case:?}: the advertised length must be untouched"
            );
        }
    }

    /// RULE: every value the body already carried is written back byte for byte — the
    /// digits of a timestamp above all, which no re-rendering of a number may touch. The
    /// rows differ along the kind of value sitting beside the rewritten objects.
    #[test]
    fn every_value_the_body_already_carried_is_written_back_unchanged() {
        for (case, operation, body, kept) in [
            (
                "a timestamp of many digits",
                "GetAutomationExecution",
                r#"{"AutomationExecution":{"ExecutionStartTime":1794894495.9506013,"StepExecutions":[{"ExecutionStartTime":1794894495.9506013}]}}"#,
                "1794894495.9506013",
            ),
            (
                "a trailing zero a shorter rendering would drop",
                "DescribeAutomationStepExecutions",
                r#"{"StepExecutions":[{"ExecutionEndTime":1794894495.4231250}]}"#,
                "1794894495.4231250",
            ),
            (
                "a token of its own",
                "DescribeAutomationStepExecutions",
                r#"{"StepExecutions":[{"StepName":"wait"}],"NextToken":"647a"}"#,
                r#""647a""#,
            ),
            (
                "an OpsItem summary's own created instant",
                "DescribeOpsItems",
                r#"{"OpsItemSummaries":[{"OpsItemId":"oi-0123456789ab","CreatedTime":1794894495.9506013}]}"#,
                "1794894495.9506013",
            ),
        ] {
            let rewritten = served_success_body(operation, REGION, body.as_bytes())
                .unwrap_or_else(|| panic!("case {case:?}: expected a rewritten body"));
            let rendered = String::from_utf8(rewritten).expect("the rewritten body is text");
            assert!(
                rendered.contains(kept),
                "case {case:?}: expected {kept:?} written back unchanged, got {rendered}"
            );
        }
    }

    /// A rewritten body is described by the `content-length` the renderer advertised.
    #[test]
    fn a_rewritten_body_is_described_by_its_advertised_length() {
        let body = r#"{"StepExecutions":[{"StepName":"wait"}]}"#;
        let answered = with_served_success_body(
            "DescribeAutomationStepExecutions",
            REGION,
            response(200, body),
        );
        let bytes = answered.body().bytes().expect("bytes").to_vec();
        let advertised = answered.headers().get("content-length");
        assert_eq!(
            advertised,
            Some(bytes.len().to_string().as_str()),
            "the advertised length must describe the rewritten body, got {advertised:?}"
        );
    }
}
