// SPDX-License-Identifier: CC0-1.0

//! A probe of ONE interaction: a refusal that COUNTS several clauses quotes every one of
//! their values whole.
//!
//! The rule `crate::refusal_wording_for_declared_bounds_and_arn_kinds` owns — a constraint
//! clause states the value that broke the bound as the request carried it, however long that
//! value was — is driven there over ONE violated member at a time. Restoring those values
//! takes the body of the request back off the wire, and what one refusal may read back is
//! bounded per value AND per refusal, so a request that breaks SEVERAL members at once is
//! where a bound sized for one value would show: a message that counts two clauses and
//! quotes only one of their values is the regression this suite fails on.
//!
//! The clauses are compared as a SET, because what this probe is about is the values they
//! quote rather than the order the refusal states them in (the order is
//! `crate::validation_envelope_member_forms`').

use serde_json::{json, Value};

use crate::emulator::{call, emulator, error_code, message};

/// The envelope that counts the clauses of a refusal reporting two violated members.
const ENVELOPE: &str = "2 validation errors detected: ";

/// One clause of such a refusal: the value as the request carried it, the member path, and
/// the `@length` maximum it broke.
fn too_long(value: &str, path: &str, max: usize) -> String {
    format!(
        "Value '{value}' at '{path}' failed to satisfy constraint: Member must have length \
         less than or equal to {max}"
    )
}

#[tokio::test]
async fn a_refusal_counting_two_clauses_quotes_both_submitted_values_whole() {
    let router = emulator();

    // Each row: the case, the operation, a request two of whose members are one character
    // past their own declared maximum, and the two clauses the envelope counts. The rows
    // vary how far apart the two maxima are — 255 beside 1024, and 8192 beside the widest
    // string member this model declares — so the pair that has to be quoted whole ranges
    // from a few hundred bytes to forty thousand.
    let rows: Vec<(&str, &str, Value, [String; 2])> = vec![
        (
            "a backup's name and the table it names",
            "CreateBackup",
            json!({"TableName": "a".repeat(1025), "BackupName": "b".repeat(256)}),
            [
                too_long(&"a".repeat(1025), "tableName", 1024),
                too_long(&"b".repeat(256), "backupName", 255),
            ],
        ),
        (
            "a statement and its page cursor",
            "ExecuteStatement",
            json!({"Statement": "s".repeat(8193), "NextToken": "z".repeat(32769)}),
            [
                too_long(&"s".repeat(8193), "statement", 8192),
                too_long(&"z".repeat(32769), "nextToken", 32768),
            ],
        ),
    ];

    for (case, operation, request, expected) in rows {
        let (status, answered) = call(&router, operation, request).await;
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (400, "ValidationException"),
            "case {case:?} ({operation}): expected 400 ValidationException, got {status} with \
             {} bytes of body",
            answered.to_string().len()
        );
        let stated = message(&answered);
        let counted = stated.strip_prefix(ENVELOPE);
        assert!(
            counted.is_some(),
            "case {case:?}: expected the message to open with {ENVELOPE:?}, got {} bytes \
             opening {:?}",
            stated.len(),
            stated.chars().take(60).collect::<String>()
        );
        let mut found: Vec<&str> = counted.unwrap_or_default().split("; ").collect();
        found.sort_unstable();
        let mut wanted: Vec<&str> = expected.iter().map(String::as_str).collect();
        wanted.sort_unstable();
        assert_eq!(
            found.len(),
            wanted.len(),
            "case {case:?}: expected {} clauses, got {}: {} bytes in all",
            wanted.len(),
            found.len(),
            stated.len()
        );
        for (found, wanted) in found.iter().zip(wanted.iter()) {
            assert_eq!(
                found.len(),
                wanted.len(),
                "case {case:?}: expected a clause of {} bytes quoting the whole value, got one \
                 of {} bytes",
                wanted.len(),
                found.len()
            );
            assert_eq!(
                found, wanted,
                "case {case:?}: expected each clause to quote the value the request carried"
            );
        }
    }
}
