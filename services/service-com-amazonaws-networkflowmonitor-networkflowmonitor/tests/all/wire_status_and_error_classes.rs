// SPDX-License-Identifier: CC0-1.0

//! Which STATUS and which error CODE this service puts on the wire, driven end to end
//! over its own `restJson1` protocol through the same `MultiServiceRouter` the
//! production emulator dispatches with.
//!
//! Three rules, each asserted over a TABLE whose rows differ along what the rule
//! generalizes over (the identifier's form, the operation, the referenced resource
//! type, the tag set); the recorded request of the issue these tests close is ONE row
//! of each.
//!
//! RULE 1 (the form of a service-generated identifier is part of the request's
//! SHAPE): a `scopeId` that is not of the form this service generates — the UUID shape
//! `state::scope_id` mints, which is what the real service's "internally-generated
//! identifier"s take — names no scope under any state of the store, so EVERY operation
//! that takes one refuses it with the modelled `ValidationException` (400) before it
//! consults the store, never as the absence of a resource. The rows span the ways a
//! value can fail that form (not hex, no groups, a group short or long, a group too
//! few or too many, trailing text) and every operation of this service that carries a
//! `scopeId` label — `UpdateScope` excepted, which is still a 501 stub.
//!
//! The SENTENCE that refusal words is the one the plane the request reached states:
//! the query interface (`/workloadInsights/{scopeId}/…`) carries the scope as an input
//! MEMBER and no ARN, so it names that member, while the scope resource operations
//! (`/scopes/{scopeId}`) address the scope as the resource its ARN names. Which
//! sentence belongs to which plane is a rule of its own, pinned beside the other
//! message rules in `error_message_rules`; here it is read off the operation's URI so
//! every row of this table asserts the sentence its own plane states.
//!
//! RULE 2 (a reference that resolves to nothing is refused as the operation's own
//! modelled resolution error): a request naming a scope or a monitor the store does
//! not hold is refused differently depending on WHAT the reference is to that call.
//! A control-plane call that ADDRESSES the resource reports its absence,
//! `ResourceNotFoundException` (404); a create that NAMES a scope in its body cannot
//! authorize what it cannot resolve, `AccessDeniedException` (403); and a QUERY
//! operation that resolves the owner of the query out of the request refuses the
//! identifier as input it will not accept, `ValidationException` (400). The rows span
//! the member the reference arrives in (`scopeArn`, `scopeId`, `monitorName`), the
//! resource type, the operation, and how the reference became unresolvable (never
//! minted, deleted, an ARN of another resource type, of another service, of another
//! Region). The query operations that RESOLVE no reference at all are outside this
//! rule and are pinned by `query_lifecycle.rs` instead: the three top-contributors
//! `StopQuery*`, whose output shape is empty, and
//! `GetQueryStatusMonitorTopContributors`, which has a `@required` status to report
//! and so nothing to refuse with.
//!
//! RULE 3 (a bodiless success is 204): a successful call whose output shape declares
//! NO members has no content to report, so the tag mutations answer 204 No Content.
//! Their `@http` codes are defaulted in the model, so the status is a behavioural fact
//! the recorded responses state, not something the model pins. The rows span the
//! mutation, the resource type and the tag set; the boundary is pinned too, by the
//! calls that keep 200.

use serde_json::{json, Value};
use service_com_amazonaws_networkflowmonitor_networkflowmonitor as nfm;

use crate::harness::{
    extra_region, recent_window, targets, Answer, Emulator, ACCOUNT_ID, REGION, SIGNING_NAME,
};
use crate::resource_tags::{create, KINDS};

/// The status a success that reports content answers with (the protocol default the
/// model leaves in place).
const OK: u16 = 200;

/// The status a success with no content to report answers with.
const NO_CONTENT: u16 = 204;

/// The status a fault in the request's own shape answers with.
const BAD_REQUEST: u16 = 400;

/// The status a reference the service can neither resolve nor authorize answers with.
const FORBIDDEN: u16 = 403;

/// The status the absence of a resource answers with.
const NOT_FOUND: u16 = 404;

const VALIDATION: &str = "ValidationException";
const ACCESS_DENIED: &str = "AccessDeniedException";
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// A `queryId` of the form this service mints that no `StartQuery*` here minted. Every
/// row that uses it is decided by the SCOPE or MONITOR its URI names where the handler
/// resolves one at all, so the id only has to be well formed.
const UNMINTED_QUERY_ID: &str = "00000000-0000-4000-9000-ffffffffffff";

/// The terminal status a top-contributors status read reports for a `queryId` the store
/// holds no query under (`QueryStatus`' `SUCCEEDED`).
const SUCCEEDED: &str = "SUCCEEDED";

/// Whether `answer` carries `code`, whichever slot this protocol puts it in:
/// the harness's own accessor, so every suite reads the code one way.
fn is_error(answer: &Answer, code: &str) -> bool {
    answer.is_error(code)
}

/// Assert a refusal's STATUS and CODE — the two facts a client branches on.
fn assert_refusal(case: &str, answer: &Answer, status: u16, code: &str) {
    assert_eq!(
        answer.status, status,
        "case {case:?}: expected HTTP {status}, got {} with body {}",
        answer.status, answer.body
    );
    assert!(
        is_error(answer, code),
        "case {case:?}: expected {code}, got {:?} / body {}",
        answer.error_type,
        answer.body
    );
}

/// The body the two workload-insights `StartQuery*` operations require: the window and
/// the two enums their models mark `@required`
/// (`smithy_query(query="operation",operation="StartQueryWorkloadInsightsTopContributors")`).
/// The window is inside the look-back a `startTime` is bounded by, so the start is
/// accepted whenever this suite runs.
fn workload_insights_query() -> Value {
    let (start, end) = recent_window();
    json!({
        "startTime": start,
        "endTime": end,
        "metricName": "TIMEOUTS",
        "destinationCategory": "INTRA_AZ"
    })
}

/// The same for the monitor family, whose metric enum is `MonitorMetric`.
fn monitor_query() -> Value {
    let (start, end) = recent_window();
    json!({
        "startTime": start,
        "endTime": end,
        "metricName": "ROUND_TRIP_TIME",
        "destinationCategory": "INTRA_AZ"
    })
}

/// The sentence AWS words a query-interface call whose owning SCOPE does not exist
/// with: entirely fixed text, with no scope id and no ARN interpolated into it.
const SCOPE_DOES_NOT_EXIST: &str = "Specified scope does not exist.";

/// The monitor counterpart of [`SCOPE_DOES_NOT_EXIST`], for the query family whose
/// owner is a monitor.
const MONITOR_DOES_NOT_EXIST: &str = "Specified monitor does not exist.";

/// The sentence AWS words a QUERY call carrying a `scopeId` that is not of the
/// generated form with: the input member the identifier arrived in, and nothing of the
/// value it carried. The scope-resource operations word the same fault after the ARN
/// form they address a scope by (`nfm::state::INVALID_SCOPE_ID`).
///
/// `pub` because the message-wording suite asserts the same sentence over its own table
/// of both planes (`crate::error_message_rules`), so the two suites compare one spelling.
pub const SCOPE_ID_NOT_VALID: &str = "ScopeId provided isn't valid.";

/// One operation of this service that carries a `scopeId` `@httpLabel`.
struct ScopeOp {
    /// The operation, named in every assertion.
    operation: &'static str,
    method: &'static str,
    /// The operation's own `@http.uri`, with `{scopeId}` and `{queryId}` to fill in.
    template: &'static str,
    /// Whether the request carries a `StartQuery*` body.
    body: bool,
    /// The sentence this operation refuses an identifier of another FORM with.
    malformed_sentence: &'static str,
    /// What this operation answers for a WELL-FORMED `scopeId` the store does not
    /// hold: its own modelled resolution error, or the 200 of an operation that
    /// resolves no scope at all.
    absent_status: u16,
    /// The error class of that answer, and `None` when the absence is SERVED.
    absent_code: Option<&'static str>,
    /// The sentence that refusal words, where the rule fixes it. `None` for the
    /// control-plane readers, whose wording is built from the request's own ARN and
    /// is pinned by `error_message_rules.rs` instead, and for an operation that
    /// serves the absence rather than refusing it.
    absent_sentence: Option<&'static str>,
}

/// Every implemented operation of this service whose input carries a `scopeId`, with
/// what it answers for a scope the store does not hold: the resolution error its model
/// declares, or — for the two `StopQuery*` of this plane, whose output shape is empty
/// and which therefore report no resolution at all — the modelled 200. `UpdateScope`
/// (`PATCH /scopes/{scopeId}`) is absent because it is still a 501 scaffold — it has
/// its own issue.
const SCOPE_OPS: &[ScopeOp] = &[
    ScopeOp {
        operation: "GetScope",
        method: "GET",
        template: "/scopes/{scopeId}",
        body: false,
        malformed_sentence: nfm::state::INVALID_SCOPE_ID,
        absent_status: NOT_FOUND,
        absent_code: Some(RESOURCE_NOT_FOUND),
        absent_sentence: None,
    },
    ScopeOp {
        operation: "DeleteScope",
        method: "DELETE",
        template: "/scopes/{scopeId}",
        body: false,
        malformed_sentence: nfm::state::INVALID_SCOPE_ID,
        absent_status: NOT_FOUND,
        absent_code: Some(RESOURCE_NOT_FOUND),
        absent_sentence: None,
    },
    ScopeOp {
        operation: "StartQueryWorkloadInsightsTopContributors",
        method: "POST",
        template: "/workloadInsights/{scopeId}/topContributorsQueries",
        body: true,
        malformed_sentence: SCOPE_ID_NOT_VALID,
        absent_status: BAD_REQUEST,
        absent_code: Some(VALIDATION),
        absent_sentence: Some(SCOPE_DOES_NOT_EXIST),
    },
    ScopeOp {
        operation: "StartQueryWorkloadInsightsTopContributorsData",
        method: "POST",
        template: "/workloadInsights/{scopeId}/topContributorsDataQueries",
        body: true,
        malformed_sentence: SCOPE_ID_NOT_VALID,
        absent_status: BAD_REQUEST,
        absent_code: Some(VALIDATION),
        absent_sentence: Some(SCOPE_DOES_NOT_EXIST),
    },
    ScopeOp {
        operation: "GetQueryStatusWorkloadInsightsTopContributors",
        method: "GET",
        template: "/workloadInsights/{scopeId}/topContributorsQueries/{queryId}/status",
        body: false,
        malformed_sentence: SCOPE_ID_NOT_VALID,
        absent_status: BAD_REQUEST,
        absent_code: Some(VALIDATION),
        absent_sentence: Some(SCOPE_DOES_NOT_EXIST),
    },
    ScopeOp {
        operation: "GetQueryStatusWorkloadInsightsTopContributorsData",
        method: "GET",
        template: "/workloadInsights/{scopeId}/topContributorsDataQueries/{queryId}/status",
        body: false,
        malformed_sentence: SCOPE_ID_NOT_VALID,
        absent_status: BAD_REQUEST,
        absent_code: Some(VALIDATION),
        absent_sentence: Some(SCOPE_DOES_NOT_EXIST),
    },
    ScopeOp {
        // An empty output shape and no modelled absence: the stop asks only that the
        // query not go on running, which is already true when nothing resolves.
        operation: "StopQueryWorkloadInsightsTopContributors",
        method: "DELETE",
        template: "/workloadInsights/{scopeId}/topContributorsQueries/{queryId}",
        body: false,
        malformed_sentence: SCOPE_ID_NOT_VALID,
        absent_status: OK,
        absent_code: None,
        absent_sentence: None,
    },
    ScopeOp {
        operation: "StopQueryWorkloadInsightsTopContributorsData",
        method: "DELETE",
        template: "/workloadInsights/{scopeId}/topContributorsDataQueries/{queryId}",
        body: false,
        malformed_sentence: SCOPE_ID_NOT_VALID,
        absent_status: OK,
        absent_code: None,
        absent_sentence: None,
    },
    ScopeOp {
        operation: "GetQueryResultsWorkloadInsightsTopContributors",
        method: "GET",
        template: "/workloadInsights/{scopeId}/topContributorsQueries/{queryId}/results",
        body: false,
        malformed_sentence: SCOPE_ID_NOT_VALID,
        absent_status: BAD_REQUEST,
        absent_code: Some(VALIDATION),
        absent_sentence: Some(SCOPE_DOES_NOT_EXIST),
    },
    ScopeOp {
        operation: "GetQueryResultsWorkloadInsightsTopContributorsData",
        method: "GET",
        template: "/workloadInsights/{scopeId}/topContributorsDataQueries/{queryId}/results",
        body: false,
        malformed_sentence: SCOPE_ID_NOT_VALID,
        absent_status: BAD_REQUEST,
        absent_code: Some(VALIDATION),
        absent_sentence: Some(SCOPE_DOES_NOT_EXIST),
    },
];

impl ScopeOp {
    /// This operation's request for `scope_id`.
    async fn call(&self, emulator: &Emulator, scope_id: &str) -> Answer {
        let uri = self
            .template
            .replace("{scopeId}", scope_id)
            .replace("{queryId}", UNMINTED_QUERY_ID);
        let body = self.body.then(workload_insights_query);
        emulator.call(self.method, &uri, body).await
    }
}

/// Values that are NOT of the form a `scopeId` takes, for a table that spans the class
/// rather than repeating one spelling; the first is the identifier the recorded request
/// carried. `pub` because the message rules read the same catalog
/// (`crate::error_message_rules`), so one table of malformed forms serves both suites.
pub const MALFORMED_SCOPE_IDS: &[(&str, &str)] = &[
    ("an identifier of another service's form", "sc-tor-b66da349"),
    ("a bare word", "not-a-scope-id"),
    ("a single digit", "0"),
    ("a monitor-style name", "scope_1.live-2"),
    (
        "the right 32 hex digits with no groups",
        "00000000000040008000000000000001",
    ),
    ("one group short", "00000000-0000-4000-8000"),
    (
        "one group too many",
        "00000000-0000-4000-8000-000000000001-0000",
    ),
    (
        "a group one character short",
        "0000000-0000-4000-8000-000000000001",
    ),
    (
        "a group one character long",
        "000000000-0000-4000-8000-000000000001",
    ),
    (
        "a non-hex character in a group",
        "0000000g-0000-4000-8000-000000000001",
    ),
    (
        "a well-formed id with trailing text",
        "00000000-0000-4000-8000-000000000001x",
    ),
];

/// Values that ARE of the form a `scopeId` takes but name no scope in the store. The
/// hex is accepted in either case, and the version and variant nibbles are not part of
/// the form, so a client handed an id by another account's service is told the scope is
/// absent rather than that its request is malformed.
const WELL_FORMED_UNKNOWN_SCOPE_IDS: &[(&str, &str)] = &[
    (
        "an id of the shape this service mints, never minted here",
        "00000000-0000-4000-8000-00000000ffff",
    ),
    ("all-f hex", "ffffffff-ffff-4fff-8fff-ffffffffffff"),
    ("the same hex upper-cased", "FFFFFFFF-FFFF-4FFF-8FFF-FFFFFFFFFFFE"),
    (
        "other version and variant nibbles",
        "abcdef01-2345-6789-abcd-ef0123456789",
    ),
];

/// RULE 1: a `scopeId` of another form is a fault in the request's shape — 400
/// `ValidationException` — for every operation that takes one, decided before the
/// store is consulted. The sentence names what the caller supplied: the input member
/// on a query call, the ARN form on the operations that address the scope itself.
#[tokio::test]
async fn a_scope_id_of_another_form_is_refused_for_its_shape() {
    let emulator = Emulator::new();
    // A real scope exists, so a refusal is about the id's form and not about an empty
    // store.
    let live = emulator
        .create_scope(json!({ "targets": targets(&[("123456789012", "us-east-1")]) }))
        .await;
    assert_eq!(
        live.status, OK,
        "the anchor scope must be created, got {} with body {}",
        live.status, live.body
    );

    for (fault, scope_id) in MALFORMED_SCOPE_IDS {
        for op in SCOPE_OPS {
            let case = format!("{} / {fault} ({scope_id:?})", op.operation);
            let answer = op.call(&emulator, scope_id).await;
            assert_refusal(&case, &answer, BAD_REQUEST, VALIDATION);
            assert_eq!(
                answer.sentence(),
                op.malformed_sentence,
                "case {case:?}: expected the invalid-identifier wording {:?}, got {:?}",
                op.malformed_sentence,
                answer.sentence()
            );
        }
    }

    // The complement: the SAME operations never answer that refusal for the live id,
    // so the rows above are about the form and nothing else. Each operation gets a
    // fresh store, because one of them (`DeleteScope`) removes the scope it is given.
    for op in SCOPE_OPS {
        let case = format!("{} / the live scope id", op.operation);
        let emulator = Emulator::new();
        let live = emulator
            .create_scope(json!({ "targets": targets(&[("123456789012", "us-east-1")]) }))
            .await;
        let answer = op.call(&emulator, &live.text("scopeId")).await;
        assert_ne!(
            answer.sentence(),
            op.malformed_sentence,
            "case {case:?}: a well-formed id must not be refused for its form, got {} with \
             body {}",
            answer.status,
            answer.body
        );
        assert_ne!(
            answer.status, FORBIDDEN,
            "case {case:?}: a scope the store holds must not be refused as unauthorizable, \
             got body {}",
            answer.body
        );
    }
}

/// RULE 2, through a `scopeId`: a WELL-FORMED id the store does not hold is the
/// operation's own resolution error — 404 for the control-plane readers that ADDRESS
/// the scope, and 400 with the fixed missing-scope sentence for every query operation
/// that resolves the owner of a query out of the request — except on the operations
/// that resolve no scope at all, where it is served.
#[tokio::test]
async fn a_well_formed_scope_id_the_store_does_not_hold_is_the_operations_resolution_error() {
    let emulator = Emulator::new();
    let live = emulator
        .create_scope(json!({ "targets": targets(&[("123456789012", "us-east-1")]) }))
        .await;
    let live_id = live.text("scopeId");

    for (form, scope_id) in WELL_FORMED_UNKNOWN_SCOPE_IDS {
        assert_ne!(
            *scope_id, live_id,
            "the unknown-id table must not name the live scope"
        );
        for op in SCOPE_OPS {
            let case = format!("{} / {form} ({scope_id:?})", op.operation);
            let answer = op.call(&emulator, scope_id).await;
            match op.absent_code {
                Some(code) => {
                    assert_refusal(&case, &answer, op.absent_status, code);
                    if let Some(sentence) = op.absent_sentence {
                        assert_eq!(
                            answer.sentence(),
                            sentence,
                            "case {case:?}: expected the fixed sentence {sentence:?}, got {:?}",
                            answer.sentence()
                        );
                    }
                }
                // The operations that resolve no scope at all serve the call instead.
                None => assert_eq!(
                    answer.status, op.absent_status,
                    "case {case:?}: expected HTTP {}, got {} with body {}",
                    op.absent_status, answer.status, answer.body
                ),
            }
        }
    }
}

/// One reference that resolves to nothing, and what the operation carrying it answers.
struct Reference {
    /// What this row varies, named in every assertion.
    case: &'static str,
    operation: &'static str,
    method: &'static str,
    /// The request URI (already carrying any unresolvable label).
    uri: String,
    body: Option<Value>,
    status: u16,
    code: &'static str,
    /// The sentence the refusal words.
    sentence: &'static str,
}

/// RULE 2, through every member a reference arrives in: an ARN or a name that resolves
/// to no scope or monitor is 403 `AccessDeniedException` where a create NAMES it in its
/// body, 404 where a control-plane reader ADDRESSES it, and 400 with the fixed
/// missing-owner sentence on every query operation, which resolves the query's owner
/// out of the request before anything else.
#[tokio::test]
async fn an_unresolvable_scope_or_monitor_reference_is_the_modelled_refusal() {
    let emulator = Emulator::new();

    // A live scope and a live monitor, so every refusal below is about the reference
    // and not about an empty store.
    let scope_arn = emulator.scope_for_monitors().await;
    let live_monitor = "wire-anchor-monitor";
    let created = emulator
        .create_monitor(json!({
            "monitorName": live_monitor,
            "scopeArn": scope_arn,
            "localResources": [{ "type": "AWS::EC2::VPC", "identifier": "vpc-1" }]
        }))
        .await;
    assert_eq!(
        created.status, OK,
        "the anchor monitor must be created, got {} with body {}",
        created.status, created.body
    );
    let monitor_arn = created.text("monitorArn");

    // A scope that existed and is gone: its ARN is still well formed, so the refusal
    // is the store answering rather than the ARN's shape. It claims another Region's
    // scope slot, so the anchor scope above stays live.
    let retired = emulator
        .create_scope_in(
            extra_region(0),
            json!({ "targets": targets(&[("210987654321", "eu-west-1")]) }),
        )
        .await;
    let retired_arn = retired.text("scopeArn");
    assert_eq!(
        emulator.delete_scope(&retired.text("scopeId")).await.status,
        OK,
        "the scope to retire must delete cleanly"
    );

    // `CreateMonitor` models no `ResourceNotFoundException`, so every unresolvable
    // `scopeArn` is the modelled 403 — whatever the ARN's resource segment looks like,
    // because nothing inspects the id INSIDE an ARN.
    let unresolvable_arns: Vec<(&str, String)> = vec![
        (
            "a scope ARN for an id this store never minted",
            format!(
                "arn:aws:{SIGNING_NAME}:{REGION}:{ACCOUNT_ID}:scope/\
                 00000000-0000-4000-8000-00000000ffff"
            ),
        ),
        (
            "a scope ARN whose id is not even of the generated form",
            format!("arn:aws:{SIGNING_NAME}:{REGION}:{ACCOUNT_ID}:scope/sc-tor-b66da349"),
        ),
        ("the ARN of a scope deleted earlier", retired_arn.clone()),
        (
            "a live monitor's ARN: this service's, but not a scope",
            monitor_arn.clone(),
        ),
        (
            "a scope ARN in another Region",
            scope_arn.replace(REGION, "eu-central-1"),
        ),
        (
            "a scope ARN in another account",
            scope_arn.replace(ACCOUNT_ID, "123456789012"),
        ),
        (
            "another service's ARN",
            format!("arn:aws:ec2:{REGION}:{ACCOUNT_ID}:vpc/vpc-01234567"),
        ),
    ];

    for (index, (case, arn)) in unresolvable_arns.iter().enumerate() {
        let name = format!("wire-refused-{index}");
        let answer = emulator
            .create_monitor(json!({
                "monitorName": name,
                "scopeArn": arn,
                "localResources": [{ "type": "AWS::EC2::VPC", "identifier": "vpc-1" }]
            }))
            .await;
        assert_refusal(
            &format!("CreateMonitor / {case}"),
            &answer,
            FORBIDDEN,
            ACCESS_DENIED,
        );
        // A refusal stores nothing.
        assert_eq!(
            emulator.get_monitor(&name).await.status,
            NOT_FOUND,
            "case {case:?}: a refused create must store nothing"
        );
    }

    // The reference is what was refused: the live scope's ARN is accepted by the very
    // same request.
    let accepted = emulator
        .create_monitor(json!({
            "monitorName": "wire-accepted",
            "scopeArn": scope_arn,
            "localResources": [{ "type": "AWS::EC2::VPC", "identifier": "vpc-1" }]
        }))
        .await;
    assert_eq!(
        accepted.status, OK,
        "the live scope's ARN must be accepted, got {} with body {}",
        accepted.status, accepted.body
    );

    // The query plane, over both parent types and all four operation families: where an
    // operation resolves the parent its URI names, it does so before the query id, so an
    // absent parent is the fixed missing-owner refusal of the kind the URI named.
    const ABSENT_MONITOR: &str = "wire-absent-monitor";
    const ABSENT_SCOPE: &str = "00000000-0000-4000-8000-00000000fffe";
    let references = vec![
        Reference {
            case: "a monitorName the store does not hold",
            operation: "StartQueryMonitorTopContributors",
            method: "POST",
            uri: format!("/monitors/{ABSENT_MONITOR}/topContributorsQueries"),
            body: Some(monitor_query()),
            status: BAD_REQUEST,
            code: VALIDATION,
            sentence: MONITOR_DOES_NOT_EXIST,
        },
        Reference {
            // This family DOES model `ResourceNotFoundException` — for the `queryId`
            // it addresses. The OWNER it resolves first is still the fixed refusal.
            case: "a monitorName the store does not hold",
            operation: "GetQueryResultsMonitorTopContributors",
            method: "GET",
            uri: format!(
                "/monitors/{ABSENT_MONITOR}/topContributorsQueries/{UNMINTED_QUERY_ID}/results"
            ),
            body: None,
            status: BAD_REQUEST,
            code: VALIDATION,
            sentence: MONITOR_DOES_NOT_EXIST,
        },
        Reference {
            case: "a scopeId the store does not hold",
            operation: "StartQueryWorkloadInsightsTopContributors",
            method: "POST",
            uri: format!("/workloadInsights/{ABSENT_SCOPE}/topContributorsQueries"),
            body: Some(workload_insights_query()),
            status: BAD_REQUEST,
            code: VALIDATION,
            sentence: SCOPE_DOES_NOT_EXIST,
        },
        Reference {
            case: "a scopeId the store does not hold",
            operation: "GetQueryStatusWorkloadInsightsTopContributorsData",
            method: "GET",
            uri: format!(
                "/workloadInsights/{ABSENT_SCOPE}/topContributorsDataQueries/\
                 {UNMINTED_QUERY_ID}/status"
            ),
            body: None,
            status: BAD_REQUEST,
            code: VALIDATION,
            sentence: SCOPE_DOES_NOT_EXIST,
        },
        Reference {
            case: "a scopeId the store does not hold",
            operation: "GetQueryResultsWorkloadInsightsTopContributors",
            method: "GET",
            uri: format!(
                "/workloadInsights/{ABSENT_SCOPE}/topContributorsQueries/\
                 {UNMINTED_QUERY_ID}/results"
            ),
            body: None,
            status: BAD_REQUEST,
            code: VALIDATION,
            sentence: SCOPE_DOES_NOT_EXIST,
        },
    ];

    for reference in references {
        let answer = emulator
            .call(reference.method, &reference.uri, reference.body)
            .await;
        let case = format!("{} / {}", reference.operation, reference.case);
        assert_refusal(&case, &answer, reference.status, reference.code);
        assert_eq!(
            answer.sentence(),
            reference.sentence,
            "case {case:?}: expected the fixed sentence {:?}, got {:?}",
            reference.sentence,
            answer.sentence()
        );
    }

    // RULE 2's boundary: the operations that report no resolution of their own SERVE the
    // very same unresolvable parent. The three top-contributors stops have an empty
    // output shape, and the monitor status read has a `@required` status to report, so
    // neither has an absence to answer with (`query_lifecycle.rs` spans the class).
    for (operation, method, uri) in [
        (
            "StopQueryMonitorTopContributors",
            "DELETE",
            format!("/monitors/{ABSENT_MONITOR}/topContributorsQueries/{UNMINTED_QUERY_ID}"),
        ),
        (
            "StopQueryWorkloadInsightsTopContributors",
            "DELETE",
            format!(
                "/workloadInsights/{ABSENT_SCOPE}/topContributorsQueries/{UNMINTED_QUERY_ID}"
            ),
        ),
        (
            "StopQueryWorkloadInsightsTopContributorsData",
            "DELETE",
            format!(
                "/workloadInsights/{ABSENT_SCOPE}/topContributorsDataQueries/{UNMINTED_QUERY_ID}"
            ),
        ),
    ] {
        let answer = emulator.call(method, &uri, None).await;
        assert_eq!(
            answer.status, OK,
            "case {operation:?}: expected HTTP {OK} for an unresolvable parent, got {} with \
             body {}",
            answer.status, answer.body
        );
    }

    let status = emulator
        .call(
            "GET",
            &format!(
                "/monitors/{ABSENT_MONITOR}/topContributorsQueries/{UNMINTED_QUERY_ID}/status"
            ),
            None,
        )
        .await;
    assert_eq!(
        status.status, OK,
        "case \"GetQueryStatusMonitorTopContributors\": expected HTTP {OK} for an unresolvable \
         monitor, got {} with body {}",
        status.status, status.body
    );
    assert_eq!(
        status.text("status"),
        SUCCEEDED,
        "case \"GetQueryStatusMonitorTopContributors\": expected {SUCCEEDED} for a query the \
         store holds nothing under, got {:?}",
        status.text("status")
    );

    // And with the LIVE monitor the same status read is not the missing-owner refusal:
    // a query id that names nothing under a parent that EXISTS is a different fault.
    let under_live = emulator
        .call(
            "GET",
            &format!(
                "/monitors/{live_monitor}/topContributorsQueries/{UNMINTED_QUERY_ID}/status"
            ),
            None,
        )
        .await;
    assert_ne!(
        under_live.sentence(),
        MONITOR_DOES_NOT_EXIST,
        "a query id under a live monitor must not be refused as a missing monitor, got {} \
         with body {}",
        under_live.status,
        under_live.body
    );
}

/// One row of the tag-mutation table: what to apply, and the tag set the resource must
/// carry afterwards.
struct TagStep {
    case: &'static str,
    /// `Some(tags)` for a `TagResource`, `None` for an `UntagResource` of `keys`.
    tags: Option<Value>,
    keys: Vec<&'static str>,
    expected: Value,
}

/// RULE 3: every successful tag mutation answers 204 with no content — and still
/// writes, which the reader proves.
#[tokio::test]
async fn a_tag_mutation_answers_204_with_no_content_and_still_writes() {
    for kind in KINDS {
        let emulator = Emulator::new();
        let resource = create(
            &emulator,
            *kind,
            41,
            Some(&json!({ "env": "prod", "owner": "net" })),
        )
        .await;

        // The rows differ along the mutation, the number of keys, the key and value
        // form, and whether the call changes anything at all. The recorded case (one
        // key onto a resource, then that key removed) is the second and the last row.
        let steps = vec![
            TagStep {
                case: "a tag request that changes nothing",
                tags: Some(json!({})),
                keys: Vec::new(),
                expected: json!({ "env": "prod", "owner": "net" }),
            },
            TagStep {
                case: "one new key (the recorded case)",
                tags: Some(json!({ "k": "v" })),
                keys: Vec::new(),
                expected: json!({ "env": "prod", "owner": "net", "k": "v" }),
            },
            TagStep {
                case: "several keys at once, adding and replacing together",
                tags: Some(json!({ "env": "staging", "team": "net-eng", "note": "" })),
                keys: Vec::new(),
                expected: json!({
                    "env": "staging", "owner": "net", "k": "v", "team": "net-eng", "note": ""
                }),
            },
            TagStep {
                case: "the same tag request replayed (@idempotent)",
                tags: Some(json!({ "env": "staging", "team": "net-eng", "note": "" })),
                keys: Vec::new(),
                expected: json!({
                    "env": "staging", "owner": "net", "k": "v", "team": "net-eng", "note": ""
                }),
            },
            TagStep {
                case: "an untag of a key the resource does not carry",
                tags: None,
                keys: vec!["never-set"],
                expected: json!({
                    "env": "staging", "owner": "net", "k": "v", "team": "net-eng", "note": ""
                }),
            },
            TagStep {
                case: "an untag of several keys at once",
                tags: None,
                keys: vec!["team", "note", "owner"],
                expected: json!({ "env": "staging", "k": "v" }),
            },
            TagStep {
                case: "an untag of the recorded key",
                tags: None,
                keys: vec!["k"],
                expected: json!({ "env": "staging" }),
            },
        ];

        for step in steps {
            let case = format!("{kind:?}/{}", step.case);
            let answer = match &step.tags {
                Some(tags) => emulator.tag_resource(resource.arn(), tags).await,
                None => emulator.untag_resource(resource.arn(), &step.keys).await,
            };
            assert_eq!(
                answer.status, NO_CONTENT,
                "case {case:?}: expected HTTP {NO_CONTENT}, got {} with body {}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.error_type, "",
                "case {case:?}: a 204 is a success and carries no error code, got {:?}",
                answer.error_type
            );
            // "No content": nothing for a client to parse — no body, or a body with no
            // members.
            let empty_body =
                answer.body.is_null() || answer.body.as_object().is_some_and(|it| it.is_empty());
            assert!(
                empty_body,
                "case {case:?}: expected no content, got body {}",
                answer.body
            );

            // A 204 is never an excuse for doing nothing: the write landed, and both
            // the tag reader and the record itself report it.
            let listing = emulator.list_tags(resource.arn()).await;
            assert_eq!(
                listing.member("tags"),
                &step.expected,
                "case {case:?}: expected {}, got {}",
                step.expected,
                listing.member("tags")
            );
            let read = resource.read(&emulator).await;
            assert_eq!(
                read.member("tags"),
                &step.expected,
                "case {case:?}: expected the record to carry {}, got {}",
                step.expected,
                read.member("tags")
            );
        }
    }
}

/// RULE 3's boundary: 204 is for a success with NO content. A success that reports
/// content keeps 200, and so does a success whose output structure is memberless but
/// whose status no recorded response states — the deletes and the query stop, which
/// keep the model's defaulted code.
#[tokio::test]
async fn a_success_outside_the_rule_keeps_200() {
    let emulator = Emulator::new();

    let scope = emulator
        .create_scope(json!({ "targets": targets(&[("123456789012", "us-east-1")]) }))
        .await;
    let scope_id = scope.text("scopeId");
    let scope_arn = scope.text("scopeArn");
    let monitor_name = "wire-boundary-monitor";
    let monitor = emulator
        .create_monitor(json!({
            "monitorName": monitor_name,
            "scopeArn": scope_arn,
            "localResources": [{ "type": "AWS::EC2::VPC", "identifier": "vpc-1" }]
        }))
        .await;

    // A started query, so the stop below has one to stop.
    let started = emulator
        .call(
            "POST",
            &format!("/monitors/{monitor_name}/topContributorsQueries"),
            Some(monitor_query()),
        )
        .await;
    let query_id = started.text("queryId");

    for (case, answer) in [
        ("CreateScope (output carries members)", &scope),
        ("CreateMonitor (output carries members)", &monitor),
        ("StartQueryMonitorTopContributors", &started),
    ] {
        assert_eq!(
            answer.status, OK,
            "case {case:?}: expected HTTP {OK}, got {} with body {}",
            answer.status, answer.body
        );
    }

    for (case, answer) in [
        ("GetScope", emulator.get_scope(&scope_id).await),
        ("GetMonitor", emulator.get_monitor(monitor_name).await),
        (
            "ListTagsForResource",
            emulator.list_tags(&scope_arn).await,
        ),
        (
            // A memberless output whose status no recording states: it keeps the
            // model's defaulted 200.
            "StopQueryMonitorTopContributors",
            emulator
                .call(
                    "DELETE",
                    &format!("/monitors/{monitor_name}/topContributorsQueries/{query_id}"),
                    None,
                )
                .await,
        ),
        ("DeleteMonitor", emulator.delete_monitor(monitor_name).await),
        ("DeleteScope", emulator.delete_scope(&scope_id).await),
    ] {
        assert_eq!(
            answer.status, OK,
            "case {case:?}: expected HTTP {OK}, got {} with body {}",
            answer.status, answer.body
        );
    }
}
