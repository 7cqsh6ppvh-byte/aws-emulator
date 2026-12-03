// SPDX-License-Identifier: CC0-1.0

//! The refusal of a traffic policy document whose ENTRY POINT resolves to nothing
//! the document declares, end to end over the router.
//!
//! The rule under test: **a traffic policy document whose declared entry point —
//! `StartEndpoint`, naming one of the document's `Endpoints`, or `StartRule`,
//! naming one of its `Rules` — names an entry the document does not declare is
//! refused with the modelled `InvalidTrafficPolicyDocument` (HTTP 400) and the
//! fixed sentence "No start reference was found.", which quotes no part of the
//! submitted document.** The constraint is the one the "Traffic Policy Document
//! Format" reference states for an entry point: it is a REFERENCE, so the
//! document has to declare the definition it points at. One clause for both
//! members, because the constraint is one.
//!
//! The rows differ along what the rule generalises over: WHICH member carried
//! the unresolved reference (`StartEndpoint`, `StartRule`), HOW it fails to
//! resolve (the block declares other entries, the block is empty, the block is
//! absent, the name is declared in the OTHER block), the record type the
//! document declares, and the FORM of the name that could not be resolved (a
//! short name, a name carrying separators, a long one). Renaming nothing else,
//! each row must be refused with the SAME sentence — which is what a message
//! echoing the submitted name cannot do. A document whose two references BOTH
//! resolve to nothing earns the clause once, which the sibling suites
//! `refusal_message_rules` and `refusal_message_forms` assert beside the other
//! clauses such a document also earns.
//!
//! The positive controls are the other half of the same rule: a document whose
//! entry point DOES resolve — through an endpoint or through a rule — breaks no
//! constraint and is created, so the refusal is about the reference and not
//! about declaring one at all.
//!
//! Both operations that take a document are driven: the create and the version
//! create run the same validator, so each row is asserted through both.

use service_com_amazonaws_route53_awsdnsv20130401::state::TRAFFIC_POLICY_FORMAT_VERSION;

use crate::hosted_zone_records::router;
use crate::refusal_message_rules::{message_of, NO_START_REFERENCE};
use crate::traffic_policies::{
    create_policy, document_with_start_endpoint, document_with_start_rule, policy_of,
};
use crate::traffic_policy_versions::create_version;

/// The modelled error a document the format does not define is refused with:
/// `CreateTrafficPolicy` binds `InvalidTrafficPolicyDocument` with `httpError`
/// 400 (smithy_query(query="operation",operation="CreateTrafficPolicy")).
const DOCUMENT_ERROR: &str = "InvalidTrafficPolicyDocument";

/// One document to submit, and the name its entry point could not resolve —
/// which the refusal must NOT carry.
struct StartReferenceRow {
    case: &'static str,
    document: String,
    unresolved: &'static str,
}

/// A document declaring `record_type`, the endpoints `endpoints` (already
/// written as the block's JSON members) and the entry point `entry` (likewise),
/// so a row can declare a start that names nothing, a start of either member and
/// a block that is empty or absent.
fn document(record_type: &str, entry: &str, endpoints: Option<&str>, rules: Option<&str>) -> String {
    let endpoints = endpoints
        .map(|members| format!(",\"Endpoints\":{{{members}}}"))
        .unwrap_or_default();
    let rules = rules
        .map(|members| format!(",\"Rules\":{{{members}}}"))
        .unwrap_or_default();
    format!(
        "{{\"AWSPolicyFormatVersion\":\"{TRAFFIC_POLICY_FORMAT_VERSION}\",\
         \"RecordType\":\"{record_type}\",{entry}{endpoints}{rules}}}"
    )
}

/// One endpoint's declaration, as the `Endpoints` block maps a name to it.
fn endpoint(name: &str, value: &str) -> String {
    format!("\"{name}\":{{\"Type\":\"value\",\"Value\":\"{value}\"}}")
}

/// One failover rule's declaration over two endpoints, as the `Rules` block maps
/// a name to it.
fn failover_rule(name: &str, primary: &str, secondary: &str) -> String {
    format!(
        "\"{name}\":{{\"RuleType\":\"failover\",\
         \"Primary\":{{\"EndpointReference\":\"{primary}\"}},\
         \"Secondary\":{{\"EndpointReference\":\"{secondary}\"}}}}"
    )
}

#[tokio::test]
async fn an_unresolved_start_reference_is_refused_with_one_fixed_sentence() {
    let rows = vec![
        StartReferenceRow {
            case: "a StartEndpoint naming an endpoint the document does not declare",
            document: document(
                "A",
                "\"StartEndpoint\":\"missing\"",
                Some(&endpoint("main", "192.0.2.10")),
                None,
            ),
            unresolved: "missing",
        },
        StartReferenceRow {
            case: "a StartEndpoint naming a RULE the document declares instead",
            document: document(
                "AAAA",
                "\"StartEndpoint\":\"failover_to_secondary\"",
                Some(&format!(
                    "{},{}",
                    endpoint("primary", "2001:db8::1"),
                    endpoint("secondary", "2001:db8::2")
                )),
                Some(&failover_rule("failover_to_secondary", "primary", "secondary")),
            ),
            unresolved: "failover_to_secondary",
        },
        StartReferenceRow {
            case: "a StartRule naming a rule the document does not declare, beside one it does",
            document: document(
                "CNAME",
                "\"StartRule\":\"weighted-split\"",
                Some(&format!(
                    "{},{}",
                    endpoint("primary", "one.example.com"),
                    endpoint("secondary", "two.example.com")
                )),
                Some(&failover_rule("failover_to_secondary", "primary", "secondary")),
            ),
            unresolved: "weighted-split",
        },
        StartReferenceRow {
            case: "a StartRule with no Rules block at all",
            document: document(
                "MX",
                "\"StartRule\":\"switch\"",
                Some(&endpoint("only", "10 mail.example.com")),
                None,
            ),
            unresolved: "switch",
        },
        StartReferenceRow {
            case: "a StartRule naming an ENDPOINT the document declares instead",
            document: document(
                "TXT",
                "\"StartRule\":\"only\"",
                Some(&endpoint("only", "\\\"a text record\\\"")),
                Some(&failover_rule("failover_to_secondary", "only", "only")),
            ),
            unresolved: "only",
        },
        StartReferenceRow {
            case: "a StartEndpoint that resolves to nothing, beside an empty Rules block",
            document: document(
                "A",
                "\"StartEndpoint\":\"entrypoint\"",
                Some(&endpoint("main", "192.0.2.11")),
                Some(""),
            ),
            unresolved: "entrypoint",
        },
        StartReferenceRow {
            case: "an unresolved name carrying the separators a name may hold",
            document: document(
                "A",
                "\"StartEndpoint\":\"eu-west-1.primary_endpoint-2\"",
                Some(&endpoint("main", "192.0.2.12")),
                None,
            ),
            unresolved: "eu-west-1.primary_endpoint-2",
        },
        StartReferenceRow {
            case: "an unresolved name far longer than the ones the document declares",
            document: document(
                "AAAA",
                "\"StartEndpoint\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"",
                Some(&endpoint("main", "2001:db8::10")),
                None,
            ),
            unresolved: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        },
    ];

    let router = router();
    // The policy whose further VERSIONS take the same documents: the version
    // create runs the same validator, so every row is asserted through both
    // operations that take a document.
    let base = create_policy(
        &router,
        "start-reference-base",
        &document_with_start_endpoint("A", "192.0.2.1"),
        None,
    )
    .await;
    assert_eq!(
        base.status, 201,
        "the base policy must be created, got {} with body {}",
        base.status, base.body
    );
    let base_id = policy_of(&base, "the base policy").id;

    for row in &rows {
        let from_create = create_policy(&router, row.case, &row.document, None).await;
        let from_version = create_version(&router, &base_id, &row.document, None).await;
        for (operation, reply) in [
            ("CreateTrafficPolicy", &from_create),
            ("CreateTrafficPolicyVersion", &from_version),
        ] {
            let case = format!("{operation}: {}", row.case);
            assert_eq!(
                reply.status, 400,
                "case {case:?}: expected HTTP 400, got {} with body {}",
                reply.status, reply.body
            );
            assert_eq!(
                reply.error_code(),
                DOCUMENT_ERROR,
                "case {case:?}: expected {DOCUMENT_ERROR}, got body {}",
                reply.body
            );
            let got = message_of(reply, &case);
            assert_eq!(
                got, NO_START_REFERENCE,
                "case {case:?}: expected message {NO_START_REFERENCE:?}, got {got:?}"
            );
            // The sentence states the constraint; it quotes neither the name
            // that failed to resolve nor the member that carried it, both of
            // which are the caller's own text.
            for echoed in [row.unresolved, "StartEndpoint", "StartRule"] {
                assert!(
                    !got.contains(echoed),
                    "case {case:?}: the refusal must not quote {echoed:?} back, got {got:?}"
                );
            }
        }
    }

    // The positive controls: an entry point that DOES resolve breaks no
    // constraint, through either member.
    for (case, document) in [
        (
            "a StartEndpoint naming the endpoint it declares",
            document_with_start_endpoint("A", "192.0.2.20"),
        ),
        (
            "a StartRule naming the rule it declares",
            document_with_start_rule("AAAA", "2001:db8::20", "2001:db8::21"),
        ),
    ] {
        let accepted = create_policy(&router, case, &document, None).await;
        assert_eq!(
            accepted.status, 201,
            "case {case:?}: a resolvable entry point must be created, got {} with body {}",
            accepted.status, accepted.body
        );
        let version = create_version(&router, &base_id, &document, None).await;
        assert_eq!(
            version.status, 201,
            "case {case:?}: a resolvable entry point must be created as a version too, got {} \
             with body {}",
            version.status, version.body
        );
    }
}
