// SPDX-License-Identifier: CC0-1.0

//! The VALUE half and the member PATH of every clause a modelled-constraint refusal of
//! `PutAuditEvents` states.
//!
//! One rule: each clause of the refusal envelope states, in its value slot, the value the
//! request carried at the member the validating walk names — a COLLECTION-typed member's
//! own elements rendered in request order, a scalar member's value verbatim and IN FULL
//! however long it is, never a summary of a collection's size and never a prefix of a long
//! value — with an element of a list named at its 1-BASED position, and the envelope
//! counting one clause per violation found.
//!
//! The axes here are the ones the sibling suites leave open: WHICH position in the batch
//! the offending element sat at (`constraint_refusals` asserts the first element only),
//! how MANY violations one request carried, a request that breaks the list's own
//! `@length` and an element's constraint together — so one message holds both renderings
//! of the value slot at once — and how LONG the rejected value was, which the sibling
//! suites only ever exercise a byte or two past a declared maximum.
//!
//! The clause builders, the declared maximum and the client are the suites that own them,
//! reached rather than restated.

use crate::constraint_refusals::{
    at_most_requirement, batch_length_clause, clause, element_id_clause, message_of,
    pattern_requirement, EXTERNAL_ID_MAX_LENGTH, EXTERNAL_ID_PATTERN, GOOD_EVENT, ID_MAX_LENGTH,
    ID_PATTERN, MAX_BATCH,
};
use crate::put_audit_events::{channel_arn, ev, Ev, Harness};
use service_com_amazonaws_cloudtraildata_cloudtraildataservice::state::Channel;

/// The envelope read back: the violation count it states, and its clauses.
fn envelope(message: &str) -> (usize, Vec<String>) {
    let (count, clauses) = message
        .split_once(" validation error detected: ")
        .or_else(|| message.split_once(" validation errors detected: "))
        .unwrap_or_else(|| panic!("a refusal envelope, got {message:?}"));
    let count: usize = count
        .parse()
        .unwrap_or_else(|_| panic!("a violation count, got {count:?} in {message:?}"));
    (
        count,
        clauses.split("; ").map(str::to_string).collect::<Vec<_>>(),
    )
}

/// The clause the list member's own `@length` maximum states: the batch the request
/// carried, quoted whole, built from the template the sibling suite owns.
fn batch_clause(events: &[Ev]) -> String {
    batch_length_clause(events, &at_most_requirement(MAX_BATCH))
}

/// How many bytes of a value the framework's own validating walk quotes before it stores a
/// PREFIX of the value plus a byte count in place of it (`MAX_ECHOED_VALUE` in
/// `vendor/smithy-schema-server/src/constraints.rs`).
///
/// No clause states that rendering — no caller ever sent one — so the rows of
/// [`every_clause_quotes_a_long_value_in_full`] sit AT this length, one byte past it and far
/// past it, which is where the value half starts and stops being the framework's own text.
const FRAMEWORK_ECHO_CEILING: usize = 256;

/// A value of `len` bytes drawn from the characters `ExternalId`'s expression admits
/// (`\w`, `.`, `-`), CYCLED rather than repeated so a clause quoting only a prefix of the
/// value cannot read as one quoting the whole.
fn external_id_of(len: usize) -> String {
    admitted_value("abcdefghijklmnopqrstuvwxyz0123456789._-", len)
}

/// A value of `len` bytes drawn from the characters `AuditEvent$id`'s expression
/// ([`ID_PATTERN`]) admits, cycled for the same reason.
fn event_id_of(len: usize) -> String {
    admitted_value("abcdefghijklmnopqrstuvwxyz0123456789_-", len)
}

/// `len` bytes cycled out of `alphabet`.
fn admitted_value(alphabet: &str, len: usize) -> String {
    let admitted: Vec<char> = alphabet.chars().collect();
    (0..len).map(|at| admitted[at % admitted.len()]).collect()
}

/// A batch of `count` well-formed entries, with the entry at each 1-based position named
/// in `broken` carrying that id instead.
fn batch_breaking(count: usize, broken: &[(usize, &str)]) -> Vec<Ev> {
    (1..=count)
        .map(|position| {
            match broken.iter().find(|(offending, _)| *offending == position) {
                Some((_, id)) => ev(*id, GOOD_EVENT),
                None => ev(format!("evt-{position}"), GOOD_EVENT),
            }
        })
        .collect()
}

/// Every clause of a refusal names the member the walk found the violation at and quotes
/// the value the request carried there: a scalar verbatim at its element's 1-based
/// position, the batch itself for the list member's own bound, and a count summary never.
///
/// Spans where in the batch the offending element sat, how large the batch was, which
/// constraint class the element broke, how many violations one request carried, and a
/// request breaking the list bound and an element constraint together.
#[tokio::test]
async fn every_clause_quotes_the_value_submitted_at_the_member_it_names() {
    let harness = Harness::new();
    let arn = channel_arn("1b2c3d4e-5f60-4712-8823-94a5b6c7d8e9");
    harness.register(Channel::from_arn(&arn, "Custom").expect("a channel ARN"));

    let over_long_id = "i".repeat(ID_MAX_LENGTH + 1);
    let past_the_bound = batch_breaking(MAX_BATCH + 1, &[(7, "bad id!")]);
    let id_pattern = pattern_requirement(ID_PATTERN);

    // (case, the batch submitted, the clauses expected, in no particular order)
    let rows: Vec<(&str, Vec<Ev>, Vec<String>)> = vec![
        (
            "the only element breaks the id expression",
            batch_breaking(1, &[(1, "bad id!")]),
            vec![element_id_clause(1, "bad id!", &id_pattern)],
        ),
        (
            "the second of two elements breaks the id expression",
            batch_breaking(2, &[(2, "bad id!")]),
            vec![element_id_clause(2, "bad id!", &id_pattern)],
        ),
        (
            "the last of five elements breaks the id expression",
            batch_breaking(5, &[(5, "bad.id")]),
            vec![element_id_clause(5, "bad.id", &id_pattern)],
        ),
        (
            "the last element of a batch at the declared maximum breaks the id expression",
            batch_breaking(MAX_BATCH, &[(MAX_BATCH, "bad id!")]),
            vec![element_id_clause(MAX_BATCH, "bad id!", &id_pattern)],
        ),
        (
            "the third of four elements carries an id past its declared maximum",
            batch_breaking(4, &[(3, over_long_id.as_str())]),
            vec![element_id_clause(
                3,
                &over_long_id,
                &at_most_requirement(ID_MAX_LENGTH),
            )],
        ),
        (
            "two elements of five break the id expression",
            batch_breaking(5, &[(2, "bad id!"), (4, "worse id!")]),
            vec![
                element_id_clause(2, "bad id!", &id_pattern),
                element_id_clause(4, "worse id!", &id_pattern),
            ],
        ),
        (
            "a batch past the declared maximum one of whose elements breaks the id \
             expression",
            past_the_bound.clone(),
            vec![
                batch_clause(&past_the_bound),
                element_id_clause(7, "bad id!", &id_pattern),
            ],
        ),
    ];

    for (case, events, expected) in &rows {
        let reply = harness.put(&arn, None, events).await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {} with body {}",
            reply.status,
            reply.body
        );
        let stated = message_of(&reply);
        let (count, clauses) = envelope(&stated);
        assert_eq!(
            count,
            clauses.len(),
            "case {case:?}: the envelope counts {count} violation(s) over {} clause(s), in \
             {stated:?}",
            clauses.len()
        );
        for clause in expected {
            assert!(
                clauses.iter().any(|stated| stated == clause),
                "case {case:?}: expected the clause {clause:?}, got {clauses:?}"
            );
        }
        assert_eq!(
            clauses.len(),
            expected.len(),
            "case {case:?}: expected {} clause(s), got {clauses:?}",
            expected.len()
        );
        // A collection has a count summary in the validating walk — `<n> items` for a
        // list, `<n> entries` for a map — and no caller ever sent one, so no clause of any
        // row may state either in place of the value.
        for summary in [" items'", " entries'"] {
            assert!(
                !stated.contains(summary),
                "case {case:?}: a clause states a count summary ({summary:?}) in place of \
                 the value it rejected, got {stated:?}"
            );
        }
    }
}

/// A clause quotes a LONG rejected value in full: the whole value the request carried,
/// however far past the member's declared maximum and past the length the framework's own
/// validating walk quotes a value up to, with no prefix of it standing for the whole and no
/// byte count appended.
///
/// Spans the member the value was carried at (a query-bound scalar and a batch element's
/// id), the constraint class it broke (a `@length` maximum and a `@pattern`), how many
/// clauses one value drew, and the length of the value relative to both the framework's echo
/// ceiling and the member's own declared maximum.
#[tokio::test]
async fn every_clause_quotes_a_long_value_in_full() {
    let harness = Harness::new();
    let arn = channel_arn("7e6d5c4b-3a29-4180-9f7e-6d5c4b3a2918");
    harness.register(Channel::from_arn(&arn, "Custom").expect("a channel ARN"));

    let id_requirement = at_most_requirement(ID_MAX_LENGTH);
    let external_id_requirement = at_most_requirement(EXTERNAL_ID_MAX_LENGTH);
    let external_id_pattern = pattern_requirement(EXTERNAL_ID_PATTERN);

    // `~` is admitted by neither expression under test, so appending it breaks the
    // `@pattern` without changing anything else about the value.
    let at_the_ceiling = format!("{}~", external_id_of(FRAMEWORK_ECHO_CEILING - 1));
    let past_the_ceiling = format!("{}~", external_id_of(FRAMEWORK_ECHO_CEILING));
    let one_past_the_maximum = external_id_of(EXTERNAL_ID_MAX_LENGTH + 1);
    let far_past_the_maximum = external_id_of(4 * EXTERNAL_ID_MAX_LENGTH);
    let past_the_maximum_and_the_pattern = format!("{}~", external_id_of(EXTERNAL_ID_MAX_LENGTH));
    let long_event_id = event_id_of(4 * FRAMEWORK_ECHO_CEILING);

    // (case, the externalId submitted, the event id submitted, the clauses expected)
    let rows: Vec<(&str, Option<&str>, &str, Vec<String>)> = vec![
        (
            "an external id at the framework's echo ceiling, outside its expression",
            Some(at_the_ceiling.as_str()),
            "evt-1",
            vec![clause(&at_the_ceiling, "externalId", &external_id_pattern)],
        ),
        (
            "an external id one byte past that ceiling, outside its expression",
            Some(past_the_ceiling.as_str()),
            "evt-1",
            vec![clause(&past_the_ceiling, "externalId", &external_id_pattern)],
        ),
        (
            "an external id one byte past its declared maximum",
            Some(one_past_the_maximum.as_str()),
            "evt-1",
            vec![clause(
                &one_past_the_maximum,
                "externalId",
                &external_id_requirement,
            )],
        ),
        (
            "an external id four times its declared maximum",
            Some(far_past_the_maximum.as_str()),
            "evt-1",
            vec![clause(
                &far_past_the_maximum,
                "externalId",
                &external_id_requirement,
            )],
        ),
        (
            "an external id past its declared maximum AND outside its expression",
            Some(past_the_maximum_and_the_pattern.as_str()),
            "evt-1",
            vec![
                clause(
                    &past_the_maximum_and_the_pattern,
                    "externalId",
                    &external_id_pattern,
                ),
                clause(
                    &past_the_maximum_and_the_pattern,
                    "externalId",
                    &external_id_requirement,
                ),
            ],
        ),
        (
            "a batch element's id far past its declared maximum",
            None,
            long_event_id.as_str(),
            vec![element_id_clause(1, &long_event_id, &id_requirement)],
        ),
    ];

    for (case, external_id, id, expected) in &rows {
        let reply = harness
            .put(&arn, *external_id, &[ev(*id, GOOD_EVENT)])
            .await;
        assert_eq!(
            (reply.status, reply.error_code().as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected 400 ValidationException, got {} with body {}",
            reply.status,
            reply.body
        );
        let stated = message_of(&reply);
        let (count, clauses) = envelope(&stated);
        assert_eq!(
            count,
            clauses.len(),
            "case {case:?}: the envelope counts {count} violation(s) over {} clause(s), in \
             {stated:?}",
            clauses.len()
        );
        for expected_clause in expected {
            assert!(
                clauses.iter().any(|stated| stated == expected_clause),
                "case {case:?}: expected the clause {expected_clause:?}, got {clauses:?}"
            );
        }
        assert_eq!(
            clauses.len(),
            expected.len(),
            "case {case:?}: expected {} clause(s), got {clauses:?}",
            expected.len()
        );
        // The framework's own rendering of a value too long to interpolate is a prefix of
        // it followed by `... [<n> bytes]`, which no caller ever sent and no AWS message
        // carries, so no row may leave either part of it in the sentence.
        for marker in ["... [", " bytes]"] {
            assert!(
                !stated.contains(marker),
                "case {case:?}: a clause states the framework's elision marker \
                 ({marker:?}) in place of the value it rejected, got {stated:?}"
            );
        }
    }
}
