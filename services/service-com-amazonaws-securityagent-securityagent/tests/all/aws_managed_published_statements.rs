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
//! * the statements whose published wording is on record are asserted WHOLE, byte for
//!   byte, through both readers of a stored requirement and on two independent boots;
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
/// `task#4`), quoted in the reports that filed the paraphrases. Each string is wholly FIXED
/// catalog content: it carries no account id, region, generated id, limit or timestamp from
/// the request or from state, so the statement IS the requirement and not one run's value.
/// The rows differ along the pack the statement belongs to, which is what the voice of the
/// statement varies with, and along the subject the statement is written about — the
/// workload, its components, its accounts or its architecture document.
const RECORDED_STATEMENTS: [(&str, &str, &str); 13] = [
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
    (
        "srp-am-nist-csf",
        "ai-component-risk-assessment-and-security-integration",
        "Workloads that incorporate AI or machine learning components — such as inference \
         endpoints, LLM integrations, ML training pipelines, or AI-assisted decision \
         systems — should proactively identify and address the unique security and \
         privacy risks those components introduce. AI systems can expand a workload's \
         attack surface through adversarial input manipulation, data poisoning of training \
         or fine-tuning datasets, model inversion attacks, and large-scale privacy \
         exposure from data processing. Security risk assessment for AI components is \
         recommended to be integrated with the workload's broader threat model and risk \
         management approach, covering the full AI lifecycle from design through \
         deployment and ongoing evaluation.",
    ),
    (
        "srp-am-pci-dss",
        "anti-malware-protection-for-workload-components",
        "Workload system components should be protected against malicious software \
         through deployment of anti-malware capabilities that detect, block, or contain \
         known malware types. The solution should provide real-time or continuous \
         protection, maintain current threat definitions via automatic updates, and \
         generate audit logs. Components assessed as not susceptible to malware (e.g., \
         certain serverless functions or hardened containers) should be documented with \
         periodic re-evaluation of that determination.",
    ),
    (
        "srp-am-well-architected",
        "automated-certificate-management-architecture",
        "Architecture documents must define a certificate management strategy for \
         securing data in transit using Transport Layer Security (TLS) with automated \
         provisioning, deployment, and renewal to prevent certificate expiration \
         incidents. The design must specify how certificates are obtained, deployed to \
         services, and automatically renewed before expiration. The architecture must \
         demonstrate integration with certificate management services or automation \
         mechanisms that eliminate manual certificate lifecycle management. The design \
         must show how automated renewal prevents service disruptions from expired \
         certificates and reduces operational overhead of manual certificate tracking and \
         replacement.",
    ),
    (
        "srp-am-nist-csf",
        "compliance-driven-workload-security-design",
        "Workload architectures should reflect a clear understanding of the legal, \
         regulatory, and contractual cybersecurity obligations applicable to the data they \
         process and the services they provide. Applicable compliance regimes (such as \
         HIPAA, PCI DSS, GDPR, FISMA, or sector-specific regulations) impose minimum \
         security standards — including data protection, access control, audit logging, and \
         breach notification — that should be translated into concrete architectural \
         decisions. Contractual obligations from customers or supply chain partners may \
         impose additional requirements beyond legal minimums and should similarly be \
         incorporated into the workload's security design. Stakeholder and service \
         dependencies should be understood so that compliance scope, impact boundaries, and \
         recovery priorities are accurately reflected in the architecture.",
    ),
    (
        "srp-am-pci-dss",
        "anti-phishing-controls-for-workload-communications",
        "The workload should implement technical and automated mechanisms to detect and \
         protect against phishing attacks targeting personnel who access in-scope system \
         components. This includes anti-spoofing controls for workload-owned domains and \
         automated filtering or inspection of inbound communications. A combination of \
         approaches is recommended to reduce reliance on human judgment for identifying \
         malicious communications.",
    ),
    (
        "srp-am-pci-dss",
        "application-and-system-account-security-management",
        "Application and system accounts should be strictly managed to ensure they are used \
         only for their intended purpose and are not susceptible to misuse. These accounts \
         pose elevated security risk due to their privileged access (e.g., programmatic \
         database access) and should be designed to prevent interactive login where \
         possible, avoid hard-coded credentials, and protect authentication factors against \
         compromise through rotation and complexity requirements.",
    ),
    (
        "srp-am-well-architected",
        "automated-credential-governance-architecture",
        "Architecture documents must define how credentials used by the workload are \
         managed, rotated, and monitored throughout their lifecycle. The design must specify \
         automated mechanisms for rotating long-term credentials (database passwords, API \
         keys, service account credentials, access keys) to limit credential lifespan and \
         reduce exposure risk. The architecture must demonstrate monitoring for credential \
         misuse or anomalous usage patterns. For credentials that cannot be eliminated in \
         favor of temporary credentials (IAM roles), the design must specify rotation \
         schedules, automation approaches, and secure storage mechanisms. The architecture \
         must show how unused or obsolete credentials are identified and removed to maintain \
         least privilege.",
    ),
    (
        "srp-am-nist-csf",
        "comprehensive-logging-and-continuous-monitoring-coverage",
        "Workloads should generate structured log records across all relevant components \
         — including application logic, network traffic, runtime environments, and \
         integrations with external service providers — and make those logs continuously \
         available to monitoring and detection systems. Without deliberate design of \
         logging coverage and monitoring pipelines, the workload creates blind spots that \
         delay or prevent detection of attacks, compromises, and anomalous behavior. The \
         architecture should establish persistent visibility into the workload's \
         environment, enabling timely discovery of indicators of compromise and adverse \
         events that support effective incident response.",
    ),
    (
        "srp-am-pci-dss",
        "audit-log-protection-integrity-and-retention",
        "Audit logs generated by the workload should be protected from unauthorized \
         access, modification, and destruction to ensure their integrity and availability \
         for security investigations. Logs should be centralized to tamper-resistant \
         storage, monitored for integrity changes, and retained for a minimum of 12 months \
         with at least three months immediately accessible for analysis. This ensures that \
         even if a workload component is compromised, the audit trail remains intact and \
         useful for forensic investigation.",
    ),
    (
        "srp-am-well-architected",
        "automated-data-classification-architecture",
        "Architecture documents must define how data processed or stored by the workload \
         is classified to determine appropriate protection controls. The design must \
         specify the data classification approach used to identify sensitive data types \
         (PII, PHI, financial data, confidential business data) and distinguish them from \
         non-sensitive data. The architecture must demonstrate how data classification is \
         performed, whether through automated scanning, manual tagging, or hybrid \
         approaches. The design must show how classification results drive protection \
         decisions, ensuring sensitive data receives appropriate controls (encryption, \
         access restrictions, logging, retention policies) based on its sensitivity \
         level.",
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
/// that pack carries (empty where the pack's recorded statements open on several different
/// subjects), the phrases each one states — matched in lower case, so the position of a
/// phrase in a sentence does not decide the case — and whether the statement is a single
/// sentence.
///
/// Source: the recorded statements in [`RECORDED_STATEMENTS`] for the three framework
/// packs — the workload-design
/// voice of the NIST CSF pack ("Workloads should be designed to ...", "Workloads that
/// ... should ...", "Workload architectures should ..."), the should-statement voice of the
/// PCI DSS pack, whose subject is the workload, its components or its accounts ("Workloads
/// that store, process, or transmit payment account data should ...", "Workload system
/// components should ...", "The workload should ...", "Application and system accounts
/// should ...") and the
/// architecture-document voice of the Well-Architected pack ("Architecture documents must
/// define ... The design must ...") — and, for the base pack, the statements recorded on
/// step `task#1` of the same fixture ("Ensure the system supports security monitoring."),
/// which are published as one sentence in a voice of their own.
const PUBLISHED_STATEMENT_FORM: [(&str, &str, &[&str], bool); 4] = [
    ("srp-am-base", "", &[], true),
    ("srp-am-nist-csf", "Workload", &["workload", " should "], false),
    ("srp-am-pci-dss", "", &[" should "], false),
    (
        "srp-am-well-architected",
        "Architecture documents must define ",
        &["the design must "],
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

    for (pack_id, opening, phrases, single_statement) in PUBLISHED_STATEMENT_FORM {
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
            let lowered = description.to_lowercase();
            for phrase in phrases {
                assert!(
                    lowered.contains(phrase),
                    "case {case:?}: this pack's statements state {phrase:?}, which this \
                     one does not: {description:?}"
                );
            }
        }
    }
}
