// SPDX-License-Identifier: CC0-1.0

//! How the QUERY INTERFACE refuses a call whose OWNER it cannot resolve.
//!
//! Every operation of the top-contributors query interface that RESOLVES the monitor
//! or the scope the query hangs off — the three `StartQuery*`, the three
//! `GetQueryResults*` and the two scope-owned `GetQueryStatus*` — does so out of the
//! request's own URI before it looks at anything else. THE RULE: an identifier that
//! resolves to no such owner is input the service will not accept, so the call is
//! refused with the modelled `ValidationException` (HTTP 400) whose message is the
//! fixed sentence for the kind of owner the request named — one for a monitor, one for
//! a scope — with nothing of the request or of the store interpolated into it: no
//! name, no id, no ARN.
//!
//! Two operations resolve no owner at all and are the rule's boundary rather than its
//! subject: a `StopQuery*`, whose output shape is EMPTY, and
//! `GetQueryStatusMonitorTopContributors`, whose `status` is `@required` — neither
//! models an absence, so both answer 200 whatever the identifiers resolve to
//! ([`Op::resolves_owner`]; `query_lifecycle.rs` spans that rule over the forms of the
//! identifiers).
//!
//! The suites below assert that rule over a TABLE spanning what it generalizes over:
//! the three families (so both owner kinds, and both of the scope-owned collections),
//! all four operations of each family (so every HTTP method the interface uses, and
//! the two operations whose models DO declare a `ResourceNotFoundException` for the
//! `queryId` they address), and the FORM of the absent identifier (its length at the
//! modelled minimum and maximum, its punctuation, its hex case, a name differing from
//! a live one only in case). The recorded call of the issue these tests close is one
//! row.
//!
//! Two complements keep the rows about resolution and nothing else: the same calls
//! under a LIVE owner are never refused with that sentence, and an owner that EXISTED
//! and was deleted is refused with it — so the refusal is decided by what the store
//! holds, not by the shape of the identifier.
//!
//! The last suite pins the step BEFORE resolution on the scope-owned families: a
//! `scopeId` that could not be an identifier this service generates is refused after
//! the input MEMBER it arrived in, which is what the caller has to correct, rather than
//! after the ARN form the scope-resource operations address a scope by.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use crate::harness::{client_token, recent_window, targets, Answer, Emulator};

/// The sentence AWS words a query-interface call whose owning MONITOR does not exist
/// with: fixed text in full, with no monitor name and no ARN in it.
const MONITOR_DOES_NOT_EXIST: &str = "Specified monitor does not exist.";

/// The scope counterpart, for the two scope-owned families.
const SCOPE_DOES_NOT_EXIST: &str = "Specified scope does not exist.";

/// A `queryId` of the form this service mints that no `StartQuery*` here minted. Every
/// absent-owner row is decided by the owner the URI names, which is resolved before any
/// query lookup, so the id only has to be well formed.
const UNMINTED_QUERY_ID: &str = "00000000-0000-4000-9000-ffffffffffff";

/// Which of the three top-contributors query lifecycles a row drives. Each has its own
/// collection URI, its own metric enum and its own owner kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    /// `/monitors/{monitorName}/topContributorsQueries`, owned by a monitor.
    Monitor,
    /// `/workloadInsights/{scopeId}/topContributorsQueries`, owned by the scope.
    WorkloadInsights,
    /// `/workloadInsights/{scopeId}/topContributorsDataQueries`, owned by the scope.
    WorkloadInsightsData,
}

/// Every family, so a table spans the whole query interface.
const FAMILIES: &[Family] = &[
    Family::Monitor,
    Family::WorkloadInsights,
    Family::WorkloadInsightsData,
];

impl Family {
    /// This family's query collection under `owner`, from the `@http` URI of its
    /// `StartQuery*` operation.
    fn collection(self, owner: &str) -> String {
        match self {
            Family::Monitor => format!("/monitors/{owner}/topContributorsQueries"),
            Family::WorkloadInsights => {
                format!("/workloadInsights/{owner}/topContributorsQueries")
            }
            Family::WorkloadInsightsData => {
                format!("/workloadInsights/{owner}/topContributorsDataQueries")
            }
        }
    }

    /// A metric this family's own metric enum declares: `MonitorMetric`
    /// (`smithy_query(query="shape",shape="MonitorMetric")`) for the monitor family,
    /// `WorkloadInsightsMetric` for the other two.
    fn metric(self) -> &'static str {
        match self {
            Family::Monitor => "ROUND_TRIP_TIME",
            _ => "TIMEOUTS",
        }
    }

    /// The sentence a missing owner of this family's kind is refused with.
    fn missing_owner(self) -> &'static str {
        match self {
            Family::Monitor => MONITOR_DOES_NOT_EXIST,
            _ => SCOPE_DOES_NOT_EXIST,
        }
    }

    /// The owner kind, for grouping the sentences one kind reads.
    fn owner_kind(self) -> &'static str {
        match self {
            Family::Monitor => "monitor",
            _ => "scope",
        }
    }
}

/// One of the four operations every family binds.
#[derive(Clone, Copy, Debug)]
enum Op {
    /// `StartQuery*`: `POST` on the collection.
    Start,
    /// `GetQueryStatus*`: `GET .../{queryId}/status`.
    Status,
    /// `GetQueryResults*`: `GET .../{queryId}/results`.
    Results,
    /// `StopQuery*`: `DELETE .../{queryId}`.
    Stop,
}

/// All four, so every row of the table is driven through each of them.
const OPS: &[Op] = &[Op::Start, Op::Status, Op::Results, Op::Stop];

impl Op {
    /// This operation's request under `owner`, for `query_id`.
    fn request(
        self,
        family: Family,
        owner: &str,
        query_id: &str,
    ) -> (&'static str, String, Option<Value>) {
        let collection = family.collection(owner);
        match self {
            Op::Start => ("POST", collection, Some(start_query_body(family))),
            Op::Status => ("GET", format!("{collection}/{query_id}/status"), None),
            Op::Results => ("GET", format!("{collection}/{query_id}/results"), None),
            Op::Stop => ("DELETE", format!("{collection}/{query_id}"), None),
        }
    }

    /// Dispatch it.
    async fn call(self, emulator: &Emulator, family: Family, owner: &str, query_id: &str) -> Answer {
        let (method, uri, body) = self.request(family, owner, query_id);
        emulator.call(method, &uri, body).await
    }

    /// Whether this operation of `family` RESOLVES the query's owner at all, and so
    /// whether the missing-owner rule is about it.
    ///
    /// A `StopQuery*` has an EMPTY output shape and models no `ResourceNotFoundException`,
    /// and `GetQueryStatusMonitorTopContributors` has a `@required` `status` and models
    /// none either: neither has an absence to report, so both serve the call whatever
    /// the identifiers resolve to. The two scope-owned status reads do resolve their
    /// `scopeId`.
    fn resolves_owner(self, family: Family) -> bool {
        match self {
            Op::Stop => false,
            Op::Status => family != Family::Monitor,
            Op::Start | Op::Results => true,
        }
    }
}

/// The boundary of the rule: an operation that resolves no owner SERVES the call, so a
/// row for one asserts the success its model declares instead of a refusal.
fn assert_served(case: &str, answer: &Answer) {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: an operation that resolves no owner must serve the call, got {} with \
         body {}",
        answer.status, answer.body
    );
}

/// A `StartQuery*` body: a well-formed window inside the look-back a `startTime` is
/// bounded by, a metric of this family's own enum, and the `destinationCategory` every
/// such request carries
/// (`smithy_query(query="shape",shape="DestinationCategory")` declares UNCLASSIFIED).
fn start_query_body(family: Family) -> Value {
    let (start, end) = recent_window();
    json!({
        "startTime": start,
        "endTime": end,
        "metricName": family.metric(),
        "destinationCategory": "UNCLASSIFIED",
    })
}

/// Identifiers of a monitor's own form (`ResourceName`: length 1..255, pattern
/// `^[a-zA-Z0-9_.-]+$`) that no test here creates. The rows differ along the length
/// (both modelled bounds) and the punctuation the pattern allows.
fn absent_monitor_names() -> Vec<(&'static str, String)> {
    vec![
        ("a plain name", "absent-monitor".to_string()),
        ("the shortest name the model allows", "z".to_string()),
        (
            "every character class the pattern allows",
            "Absent.Monitor_9-x".to_string(),
        ),
        ("the longest name the model allows", "m".repeat(255)),
    ]
}

/// Identifiers of a `scopeId`'s own form (the UUID shape this service mints) that no
/// test here creates. The rows differ along the hex, its case, and the version and
/// variant nibbles, which are not part of the form.
const ABSENT_SCOPE_IDS: &[(&str, &str)] = &[
    (
        "an id of the shape this service mints",
        "00000000-0000-4000-8000-00000000ffff",
    ),
    ("all-f hex", "ffffffff-ffff-4fff-8fff-ffffffffffff"),
    (
        "the same hex upper-cased",
        "FFFFFFFF-FFFF-4FFF-8FFF-FFFFFFFFFFFE",
    ),
    (
        "other version and variant nibbles",
        "abcdef01-2345-6789-abcd-ef0123456789",
    ),
];

/// The absent owners this family's operations are driven with: each of its own
/// identifier form, so every row exercises the resolution step rather than the form
/// check that precedes it.
fn absent_owners(family: Family) -> Vec<(&'static str, String)> {
    match family {
        Family::Monitor => absent_monitor_names(),
        _ => ABSENT_SCOPE_IDS
            .iter()
            .map(|(form, id)| (*form, (*id).to_string()))
            .collect(),
    }
}

/// The refusal the rule states: 400, `ValidationException`, the fixed sentence for the
/// owner kind, and nothing of the request anywhere in the body.
fn assert_missing_owner(case: &str, answer: &Answer, sentence: &str, owner: &str) {
    assert_eq!(
        answer.status, 400,
        "case {case:?}: expected HTTP 400, got {} with body {}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.class(),
        "ValidationException",
        "case {case:?}: expected ValidationException, got {:?} with body {}",
        answer.class(),
        answer.body
    );
    assert_eq!(
        answer.sentence(),
        sentence,
        "case {case:?}: expected the fixed sentence {sentence:?}, got {:?}",
        answer.sentence()
    );
    // The sentence has no slot for a value, so the whole answer carries neither the
    // identifier the request named nor an ARN built from it. (A one-character
    // identifier is not checked for containment: a single letter says nothing about
    // interpolation.)
    let rendered = answer.body.to_string();
    if owner.len() > 1 {
        assert!(
            !rendered.contains(owner),
            "case {case:?}: the refusal must not carry the identifier {owner:?}, got {rendered}"
        );
    }
    assert!(
        !rendered.contains("arn:"),
        "case {case:?}: the refusal must not carry an ARN, got {rendered}"
    );
}

/// THE RULE, over every family, every operation and every form of absent identifier.
#[tokio::test]
async fn every_query_operation_refuses_an_absent_owner_with_the_fixed_sentence() {
    let emulator = Emulator::new();

    // One live scope exists, so a refusal is about the identifier the row names and
    // not about an empty store.
    let live = emulator
        .create_scope(json!({
            "targets": targets(&[("123456789012", "us-east-1")]),
            "clientToken": client_token(71),
        }))
        .await;
    assert_eq!(
        live.status, 200,
        "the anchor scope must be created, got {} with body {}",
        live.status, live.body
    );
    let live_scope_id = live.text("scopeId");

    // The sentences each owner kind reads, so the table cannot pass with a wording
    // that varies by operation or by identifier.
    let mut by_kind: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();

    for family in FAMILIES.iter().copied() {
        for (form, owner) in absent_owners(family) {
            assert_ne!(
                owner, live_scope_id,
                "the absent-owner table must not name the live scope"
            );
            for op in OPS.iter().copied() {
                let case = format!("{family:?}/{op:?}: {form} ({owner:?})");
                let answer = op.call(&emulator, family, &owner, UNMINTED_QUERY_ID).await;
                if !op.resolves_owner(family) {
                    assert_served(&case, &answer);
                    continue;
                }
                assert_missing_owner(&case, &answer, family.missing_owner(), &owner);
                by_kind
                    .entry(family.owner_kind())
                    .or_default()
                    .insert(answer.sentence());
            }
        }
    }

    for (kind, sentences) in &by_kind {
        assert_eq!(
            sentences.len(),
            1,
            "an absent {kind} reads ONE sentence across every operation and identifier, \
             got {sentences:?}"
        );
    }
    assert_eq!(
        by_kind.keys().copied().collect::<Vec<&str>>(),
        vec!["monitor", "scope"],
        "both owner kinds must be covered, got {:?}",
        by_kind.keys().collect::<Vec<&&str>>()
    );
}

/// The complement: under an owner the store DOES hold, no call of any family is
/// refused with the missing-owner sentence — a start is accepted and mints a query,
/// and the three id-addressed operations answer about the `queryId` instead.
#[tokio::test]
async fn a_live_owner_is_never_refused_as_a_missing_owner() {
    let emulator = Emulator::new();
    let scope_arn = emulator.scope_for_monitors().await;
    let scope_id = scope_arn
        .rsplit('/')
        .next()
        .expect("a scope ARN names its id")
        .to_string();

    let monitor_name = "owner-resolution-live";
    let created = emulator
        .create_monitor(json!({
            "monitorName": monitor_name,
            "scopeArn": scope_arn,
            "localResources": [{ "type": "AWS::EC2::VPC", "identifier": "vpc-owner-live" }],
            "clientToken": client_token(72),
        }))
        .await;
    assert_eq!(
        created.status, 200,
        "the live monitor must be created, got {} with body {}",
        created.status, created.body
    );

    for family in FAMILIES.iter().copied() {
        let owner = match family {
            Family::Monitor => monitor_name.to_string(),
            _ => scope_id.clone(),
        };

        // A start under the live owner is accepted and mints a query id.
        let started = Op::Start
            .call(&emulator, family, &owner, UNMINTED_QUERY_ID)
            .await;
        assert_eq!(
            started.status, 200,
            "case {family:?}: a start under the live owner must be accepted, got {} with \
             body {}",
            started.status, started.body
        );
        let query_id = started.text("queryId");
        assert!(
            !query_id.is_empty(),
            "case {family:?}: the start must report a queryId, got body {}",
            started.body
        );

        // And the id-addressed operations answer about the query rather than about the
        // owner — both for the id just minted and for one no start minted.
        for op in [Op::Status, Op::Results, Op::Stop] {
            for (id_case, id) in [("the minted id", query_id.as_str()), ("an unminted id", UNMINTED_QUERY_ID)] {
                let answer = op.call(&emulator, family, &owner, id).await;
                assert_ne!(
                    answer.sentence(),
                    family.missing_owner(),
                    "case {family:?}/{op:?}/{id_case}: a live owner must not be reported \
                     missing, got {} with body {}",
                    answer.status,
                    answer.body
                );
            }
        }
    }
}

/// The refusal comes from the STORE, not from the shape of the identifier: an owner
/// that existed, and the query minted under it, are both refused with the fixed
/// sentence once that owner is deleted.
#[tokio::test]
async fn an_owner_that_was_deleted_reads_the_same_fixed_sentence() {
    let emulator = Emulator::new();
    let scope_arn = emulator.scope_for_monitors().await;
    let scope_id = scope_arn
        .rsplit('/')
        .next()
        .expect("a scope ARN names its id")
        .to_string();

    let monitor_name = "owner-resolution-retired";
    let created = emulator
        .create_monitor(json!({
            "monitorName": monitor_name,
            "scopeArn": scope_arn,
            "localResources": [{ "type": "AWS::EC2::VPC", "identifier": "vpc-owner-retired" }],
            "clientToken": client_token(73),
        }))
        .await;
    assert_eq!(
        created.status, 200,
        "the monitor to retire must be created, got {} with body {}",
        created.status, created.body
    );

    // A query of each family, minted while its owner is live.
    let mut minted: Vec<(Family, String, String)> = Vec::new();
    for family in FAMILIES.iter().copied() {
        let owner = match family {
            Family::Monitor => monitor_name.to_string(),
            _ => scope_id.clone(),
        };
        let started = Op::Start
            .call(&emulator, family, &owner, UNMINTED_QUERY_ID)
            .await;
        assert_eq!(
            started.status, 200,
            "case {family:?}: the query must start while its owner is live, got {} with \
             body {}",
            started.status, started.body
        );
        minted.push((family, owner, started.text("queryId")));
    }

    // The monitor goes first: a scope a monitor still names cannot be deleted.
    assert_eq!(
        emulator.delete_monitor(monitor_name).await.status,
        200,
        "the monitor must delete"
    );
    assert_eq!(
        emulator.delete_scope(&scope_id).await.status,
        200,
        "the scope must delete"
    );

    for (family, owner, query_id) in &minted {
        for op in OPS.iter().copied() {
            let case = format!("{family:?}/{op:?}: the owner was deleted ({owner:?})");
            let answer = op.call(&emulator, *family, owner, query_id).await;
            if !op.resolves_owner(*family) {
                assert_served(&case, &answer);
                continue;
            }
            assert_missing_owner(&case, &answer, family.missing_owner(), owner);
        }
    }
}

/// The step BEFORE resolution, on the scope-owned families: a `scopeId` that could not
/// be an identifier this service generates is a fault in the request's own shape, and
/// the query interface names the input MEMBER it arrived in rather than the ARN form
/// the scope-resource operations address a scope by.
///
/// The rows span both scope-owned families, all four of their operations, and the ways
/// a value can fail the form; the two scope-resource readers are the complement, whose
/// own wording is unchanged.
#[tokio::test]
async fn a_malformed_scope_id_is_refused_after_the_member_it_arrived_in() {
    /// The sentence the query interface words it with.
    const SCOPE_ID_NOT_VALID: &str = "ScopeId provided isn't valid.";
    /// The sentence the scope-resource operations word the same fault with.
    const SCOPE_ARN_NOT_VALID: &str = "The provided Scope ARN is not valid";

    // (what about the form it breaks, the value). The rows differ along the way the
    // value fails the 8-4-4-4-12 hex form.
    let malformed = [
        ("an identifier of another service's form", "sc-tor-b66da349"),
        ("a bare word", "not-a-scope-identifier"),
        ("a single digit", "0"),
        (
            "the right hex digits with no groups",
            "00000000000040008000000000000001",
        ),
        ("one group short", "00000000-0000-4000-8000"),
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

    let emulator = Emulator::new();
    // A live scope exists, so a refusal is about the form and not about an empty store.
    let live = emulator
        .create_scope(json!({
            "targets": targets(&[("123456789012", "us-east-1")]),
            "clientToken": client_token(74),
        }))
        .await;
    assert_eq!(
        live.status, 200,
        "the anchor scope must be created, got {} with body {}",
        live.status, live.body
    );

    for (form, scope_id) in malformed {
        for family in FAMILIES.iter().copied() {
            // The monitor family takes no `scopeId`: its own label is a monitor name,
            // and a name of another form is refused by the modelled pattern at the
            // request boundary instead.
            if family == Family::Monitor {
                continue;
            }
            for op in OPS.iter().copied() {
                let case = format!("{family:?}/{op:?}: {form} ({scope_id:?})");
                let answer = op.call(&emulator, family, scope_id, UNMINTED_QUERY_ID).await;
                assert_eq!(
                    answer.status, 400,
                    "case {case:?}: expected HTTP 400, got {} with body {}",
                    answer.status, answer.body
                );
                assert_eq!(
                    answer.class(),
                    "ValidationException",
                    "case {case:?}: expected ValidationException, got {:?} with body {}",
                    answer.class(),
                    answer.body
                );
                assert_eq!(
                    answer.sentence(),
                    SCOPE_ID_NOT_VALID,
                    "case {case:?}: expected {SCOPE_ID_NOT_VALID:?}, got {:?}",
                    answer.sentence()
                );
            }
        }

        // The complement: the operations that address the scope as a resource keep
        // their own wording for the very same value.
        let case = format!("GetScope: {form} ({scope_id:?})");
        let read = emulator.get_scope(scope_id).await;
        assert_eq!(
            read.sentence(),
            SCOPE_ARN_NOT_VALID,
            "case {case:?}: the scope reader keeps its own wording, got {:?}",
            read.sentence()
        );
    }
}
