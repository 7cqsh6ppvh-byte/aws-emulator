// SPDX-License-Identifier: CC0-1.0

//! What the `description` of an AWS MANAGED security requirement says, over the wire.
//!
//! RULE under test: the requirements of a pack whose `managementType` is `AWS_MANAGED` are
//! service-published catalog content, identical in every account and region and derived
//! from nothing in the request, so each `description` is a FIXED string the emulator
//! reproduces as the pack publishes it — the statement's own words, in the voice its pack
//! publishes statements in — rather than a restatement of what the requirement is about.
//!
//! Two kinds of case, both driven through the real router (`crate::support`):
//!
//! * the statements whose published wording is on record are asserted WHOLE, byte for byte,
//!   through both readers of a stored requirement and on two independent boots;
//! * every other statement of those packs is asserted to carry its pack's published form,
//!   so a statement swapped for prose of another voice fails here even though no recording
//!   quotes it.
//!
//! The base pack is a row of its own in the second case: its rules are published as single
//! statements in a different voice, so the form asserted is per pack rather than a blanket
//! shape every managed requirement is bent into.

use serde_json::{json, Value};
use service_com_amazonaws_securityagent_securityagent::state::MAX_PAGE_SIZE;
use smithy_server_runtime::MultiServiceRouter;

use crate::support::{emulator, member, ok};

/// Every summary `ListSecurityRequirements` reports for `pack_id`, paged to the end.
async fn list_all(router: &MultiServiceRouter, pack_id: &str, case: &str) -> Vec<Value> {
    let mut summaries = Vec::new();
    let mut token: Option<String> = None;
    // One more round than there can be pages of a single entry each, so a cursor that
    // never retires fails the case instead of hanging it.
    for _ in 0..(MAX_PAGE_SIZE as usize + 2) {
        let mut request = json!({"packId": pack_id});
        if let Some(token) = &token {
            request["nextToken"] = json!(token);
        }
        let payload = ok(router, "ListSecurityRequirements", &request, case).await;
        let page = payload
            .get("securityRequirementSummaries")
            .and_then(Value::as_array)
            .unwrap_or_else(|| {
                panic!("case {case:?}: no securityRequirementSummaries list: {payload}")
            })
            .clone();
        summaries.extend(page);
        match member(&payload, "nextToken") {
            Some(next) => token = Some(next),
            None => return summaries,
        }
    }
    panic!("case {case:?}: ListSecurityRequirements never stopped handing out cursors");
}

/// The record `BatchGetSecurityRequirements` reports for one name inside `pack_id`.
async fn batch_get_one(
    router: &MultiServiceRouter,
    pack_id: &str,
    name: &str,
    case: &str,
) -> Value {
    let payload = ok(
        router,
        "BatchGetSecurityRequirements",
        &json!({"packId": pack_id, "securityRequirementNames": [name]}),
        case,
    )
    .await;
    payload
        .get("securityRequirements")
        .and_then(Value::as_array)
        .and_then(|records| records.first())
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: the batch read reported no record: {payload}"))
}

/// The published `description` of the managed requirements whose recorded wording is known,
/// written out WHOLE so that a re-worded statement fails a case instead of moving both
/// sides of the comparison at once.
///
/// Source: the recorded `description` of each of these requirements on its own step of the
/// `securityagent-catalog-list-security-requirements` fixture (steps `task#2`, `task#3` and
/// `task#4`), quoted in the report that filed the paraphrases. Each string is wholly FIXED
/// catalog content: it carries no account id, region, generated id, limit or timestamp from
/// the request or from state, so the statement IS the requirement and not one run's value.
/// The rows differ along the pack the statement belongs to, which is what the voice of the
/// statement varies with.
const RECORDED_STATEMENTS: [(&str, &str, &str); 3] = [
    (
        "srp-am-nist-csf",
        "adverse-event-analysis-and-threat-intelligence-integration",
        "Workloads should be designed to support the detection and analysis of anomalies, \
         indicators of compromise (IoCs), and other potentially adverse events. This \
         includes emitting sufficient telemetry from all workload components to enable \
         multi-source correlation, integrating cyber threat intelligence (CTI) to \
         contextualize observed anomalies against known tactics, techniques, and \
         procedures (TTPs), and establishing defined criteria for escalating adverse \
         events to formal incident declarations. The design should ensure that adverse \
         event information flows to authorized personnel and automated response tooling \
         in a timely manner, enabling accurate impact and scope estimation.",
    ),
    (
        "srp-am-pci-dss",
        "account-data-classification-and-retention-controls",
        "Workloads that store, process, or transmit payment account data should clearly \
         identify and classify cardholder data (CHD) elements—including PAN, cardholder \
         name, expiration date, and service code—and sensitive authentication data (SAD) \
         elements—including full track data, card verification codes, and PINs/PIN \
         blocks. The architecture should enforce that SAD is never retained after \
         transaction authorization, even in encrypted form. PAN, if stored \
         post-authorization, should be rendered unreadable through cryptographic means or \
         equivalent protection. Third-party services handling account data on behalf of \
         the workload should be subject to documented accountability for data protection.",
    ),
    (
        "srp-am-well-architected",
        "authenticated-network-communication-architecture",
        "Architecture documents must define how network communications are authenticated \
         to verify the identity of communicating parties. The design must specify \
         authentication mechanisms for service-to-service communications (east-west \
         traffic) and external communications (north-south traffic), rejecting the \
         principle that network boundaries alone provide sufficient trust. The \
         architecture must demonstrate authentication through cryptographic protocols \
         (TLS with certificate validation, mutual TLS, IPsec) or identity-based \
         authentication mechanisms (AWS SigV4, IAM role-based authentication). The design \
         must show that services verify caller identity before allowing communications, \
         even when services are within the same network boundary.",
    ),
];

/// RULE: a managed requirement's `description` is the statement its pack publishes, word
/// for word — the whole string is the content, so a shortened, re-voiced or extended
/// restatement of it is different content and not a different rendering of the same
/// content.
///
/// The rows are every statement whose published wording is on record, crossed with the two
/// readers that project a stored requirement (the listing and the batch read) and with two
/// independent boots, because catalog content varies with neither the reader nor the run.
#[tokio::test]
async fn a_recorded_managed_statement_is_reproduced_word_for_word() {
    for boot in 0..2 {
        let router = emulator();

        for (pack_id, name, statement) in RECORDED_STATEMENTS {
            let case = format!("boot {boot} {pack_id} / {name}");
            let summaries = list_all(&router, pack_id, &case).await;
            let summary = summaries
                .iter()
                .find(|summary| member(summary, "name").as_deref() == Some(name))
                .unwrap_or_else(|| panic!("case {case:?}: the listing does not report it"));
            let record = batch_get_one(&router, pack_id, name, &case).await;

            for (reader, payload) in [("the listing", summary), ("the batch read", &record)] {
                assert_eq!(
                    member(payload, "description").as_deref(),
                    Some(statement),
                    "case {case:?} through {reader}: expected the published statement \
                     {statement:?}, got {:?}",
                    member(payload, "description")
                );
            }
        }
    }
}

/// The form a pack publishes its requirement statements in: the opening every statement of
/// that pack carries, a clause each one states beside it, and whether the statement is a
/// single sentence.
///
/// Source: the recorded statements in [`RECORDED_STATEMENTS`] for the three framework
/// packs — the workload-design voice of the NIST CSF pack ("Workloads should be designed
/// to ...", "Workloads that ... should ..."), the workload-scoped voice of the PCI DSS pack
/// ("Workloads that store, process, or transmit payment account data should ...") and the
/// architecture-document voice of the Well-Architected pack ("Architecture documents must
/// define ... The design must ...") — and, for the base pack, the statements recorded on
/// step `task#1` of the same fixture ("Ensure the system supports security monitoring."),
/// which are published as one sentence in a voice of their own.
const PUBLISHED_STATEMENT_FORM: [(&str, &str, &str, bool); 4] = [
    ("srp-am-base", "", "", true),
    ("srp-am-nist-csf", "Workloads ", " should ", false),
    ("srp-am-pci-dss", "Workloads ", " should ", false),
    (
        "srp-am-well-architected",
        "Architecture documents must define ",
        "The design must ",
        false,
    ),
];

/// How many sentences a statement is written in: the full stops that END one, which is a
/// full stop at the end of the text or one followed by a space and a capital letter. A full
/// stop inside an abbreviation or a version (`e.g. `, `v4.0.1 `) is followed by a lower
/// case letter or a digit, so it does not end a sentence.
fn sentences(statement: &str) -> usize {
    statement
        .match_indices('.')
        .filter(|(at, _)| {
            let mut rest = statement[at + 1..].chars();
            match rest.next() {
                None => true,
                Some(' ') => rest.next().is_some_and(char::is_uppercase),
                Some(_) => false,
            }
        })
        .count()
}

/// RULE: the statements of one managed pack are published in ONE voice — the voice its
/// recorded statements are published in — so every requirement of the pack carries that
/// pack's form, not only the ones a recording quotes.
///
/// The rows are the four packs the catalog advertises crossed with every requirement each
/// one ships, so a statement rewritten in another pack's voice, or in prose of none, fails
/// here whichever pack and whichever name it is. The base pack is included to pin that the
/// form is per pack: its statements must stay single statements and must NOT take the
/// framework packs' workload-design voice.
#[tokio::test]
async fn every_managed_statement_carries_its_packs_published_form() {
    let router = emulator();

    for (pack_id, opening, clause, single_statement) in PUBLISHED_STATEMENT_FORM {
        let listed = list_all(&router, pack_id, pack_id).await;
        assert!(
            !listed.is_empty(),
            "case {pack_id:?}: the pack reported no requirements at all"
        );

        for summary in &listed {
            let name = member(summary, "name")
                .unwrap_or_else(|| panic!("case {pack_id:?}: a summary carries no name"));
            let case = format!("{pack_id} / {name}");
            let description = member(summary, "description")
                .unwrap_or_else(|| panic!("case {case:?}: no description was reported"));
            let count = sentences(&description);

            assert!(
                description.trim() == description && description.ends_with('.'),
                "case {case:?}: expected a trimmed, terminated statement, got {description:?}"
            );

            if single_statement {
                assert_eq!(
                    count, 1,
                    "case {case:?}: expected the rule's single published statement, got \
                     {count} sentences: {description:?}"
                );
                assert!(
                    !description.starts_with("Workloads ")
                        && !description.starts_with("Architecture documents "),
                    "case {case:?}: this pack publishes its rules in its own voice, not a \
                     framework pack's: {description:?}"
                );
                continue;
            }

            assert!(
                count >= 2 && description.len() >= 200,
                "case {case:?}: expected the requirement's published prose — what the \
                 workload must do and what the design must demonstrate — got {count} \
                 sentence(s) of {} characters: {description:?}",
                description.len()
            );
            assert!(
                description.starts_with(opening),
                "case {case:?}: this pack publishes its statements opening {opening:?}, \
                 got {description:?}"
            );
            assert!(
                description.contains(clause),
                "case {case:?}: this pack's statements state {clause:?}, which this one \
                 does not: {description:?}"
            );
        }
    }
}
