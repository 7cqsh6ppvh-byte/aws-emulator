// SPDX-License-Identifier: CC0-1.0

//! How each Suricata loader diagnostic a failed load answers states the
//! offending signature: with THAT reason's own quoting, not one quoting applied
//! to every reason.
//!
//! A load that did not complete is reported with the loader's own lines, and the
//! loader words its two per-signature reasons differently: the duplicate-signature
//! reason states the rule as a complete quoted string, opening AND closing the
//! quote, while the parse-error reason opens the quote and leaves it
//! unterminated, reporting the text it had got to rather than a terminated
//! string. A client splitting the reason lines reads the signature out of that
//! quoting, so each line reproducing its own is the requirement.
//!
//! The rows vary the shape of the rule the loader rejects — whether it carries a
//! quoted option at all, where that option sits, which action and protocol head
//! it — and how many rules one report rejects, since every parse-error line in a
//! report is unterminated.

use serde_json::json;

use crate::harness::{error_code, error_message, Harness};
use crate::rule_group_lifecycle::create_request;

/// The stem every line of a loader report opens with.
const REASON_PREFIX: &str = "stateful rule is invalid, reason: ";

/// The reason stem of the diagnostic for a signature whose id is already loaded.
const DUPLICATE_STEM: &str = "Duplicate signature ";

/// The reason stem of the diagnostic for the signature the loader then could not
/// parse.
const PARSE_ERROR_STEM: &str = "error parsing signature ";

/// The one line that terminates a load that did not complete.
const LOAD_FAILED: &str = "stateful rule is invalid, reason: Loading signatures failed.";

/// The generator id the service states among a loaded rule's options, as the
/// refusals report it.
const GENERATOR_OPTION: &str = "gid:1234567890;";

/// The modelled client error a refused load carries
/// (`smithy_query(query="shape",shape="InvalidRequestException")`: client error,
/// HTTP 400).
const INVALID_REQUEST: &str = "InvalidRequestException";

/// What `line` states after `stem`, i.e. the quoted-signature part of one
/// diagnostic, failing the case when the line is not that diagnostic at all.
fn stated(case: &str, line: &str, stem: &str) -> String {
    let reason = line
        .strip_prefix(REASON_PREFIX)
        .unwrap_or_else(|| panic!("case {case:?}: expected a reason line, got {line:?}"));
    reason
        .strip_prefix(stem)
        .unwrap_or_else(|| panic!("case {case:?}: expected the stem {stem:?}, got {reason:?}"))
        .to_string()
}

/// RULE: in the diagnostics a failed Suricata load answers, the
/// duplicate-signature reason states the offending rule enclosed in a leading
/// and a trailing double quote, and the parse-error reason for that same rule
/// states it after a leading double quote only, leaving the quote unterminated;
/// both state the same rule text, as the service loaded it.
#[tokio::test]
async fn each_loader_reason_states_the_signature_with_its_own_quoting() {
    // (case, the rules string, the rules the load rejects, as the service loaded
    // them — one entry per rejected rule, in load order)
    let rows: &[(&str, &str, &[&str])] = &[
        (
            // The same rule written twice, its options carrying a quoted value
            // whose own double quotes sit inside the signature the reasons quote.
            "a-repeated-rule-with-a-quoted-option",
            "pass tcp 192.0.2.0/24 any -> any 8443 (msg:\"egress 8443\"; sid:7001; rev:3;)\n\
             pass tcp 192.0.2.0/24 any -> any 8443 (msg:\"egress 8443\"; sid:7001; rev:3;)",
            &[concat!(
                r#"pass tcp 192.0.2.0/24 any -> any 8443 (msg:"egress 8443"; sid:7001; "#,
                "rev:3; gid:1234567890;)",
            )],
        ),
        (
            // No quoted option at all: the signature the reasons state carries no
            // double quote of its own.
            "a-rule-with-no-quoted-option",
            "drop udp any any -> any 53 (sid:7002;)\n\
             drop udp any any -> any 53 (sid:7002;)",
            &["drop udp any any -> any 53 (sid:7002; gid:1234567890;)"],
        ),
        (
            // The quoted option LAST, so the loaded rule's options close with one.
            "a-rule-whose-last-option-is-quoted",
            "alert tcp any any -> any 80 (sid:7003; rev:1; msg:\"admin ui\";)\n\
             alert tcp any any -> any 8080 (sid:7003; rev:1; msg:\"admin ui\";)",
            &[concat!(
                r#"alert tcp any any -> any 8080 (sid:7003; rev:1; msg:"admin ui"; "#,
                "gid:1234567890;)",
            )],
        ),
        (
            // Two rejected rules in one report: every parse-error line of it is
            // unterminated, not only the first.
            "three-rules-sharing-one-id",
            "reject tcp any any -> any 25 (sid:7004;)\n\
             reject tcp any any -> any 465 (sid:7004;)\n\
             pass ip any any -> any any (sid:7004;)",
            &[
                "reject tcp any any -> any 465 (sid:7004; gid:1234567890;)",
                "pass ip any any -> any any (sid:7004; gid:1234567890;)",
            ],
        ),
    ];

    let harness = Harness::new();
    for (case, rules, rejected_rules) in rows {
        let request = create_request(case, "STATEFUL", 100, &json!({ "Rules": rules }));
        let (status, body) = harness.call("CreateRuleGroup", &request).await;
        let message = error_message(&body);
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, INVALID_REQUEST),
            "case {case:?}: expected the load refused with 400 {INVALID_REQUEST}, got {status} \
             {body:?}"
        );

        let lines: Vec<&str> = message.lines().collect();
        assert_eq!(
            (lines.len(), lines.last().copied()),
            (rejected_rules.len() * 2 + 1, Some(LOAD_FAILED)),
            "case {case:?}: expected two diagnostics per rejected rule and the summary, got \
             {lines:?}"
        );

        for (rejected, pair) in rejected_rules
            .iter()
            .zip(lines[..lines.len() - 1].chunks(2))
        {
            let duplicate = stated(case, pair[0], DUPLICATE_STEM);
            let parse_error = stated(case, pair[1], PARSE_ERROR_STEM);
            assert_eq!(
                duplicate,
                format!("\"{rejected}\""),
                "case {case:?}: expected the duplicate-signature reason to enclose the rule in \
                 both quotes, got {duplicate:?}"
            );
            assert_eq!(
                parse_error,
                format!("\"{rejected}"),
                "case {case:?}: expected the parse-error reason to open the quote and leave it \
                 unterminated, got {parse_error:?}"
            );
            assert!(
                duplicate.ends_with('"') && !parse_error.ends_with('"'),
                "case {case:?}: expected only the duplicate-signature reason terminated, got \
                 {duplicate:?} and {parse_error:?}"
            );
            assert!(
                parse_error.contains(GENERATOR_OPTION),
                "case {case:?}: expected the parse-error reason to state the rule as loaded, got \
                 {parse_error:?}"
            );
        }
    }
}
