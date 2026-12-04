// SPDX-License-Identifier: CC0-1.0

//! A probe of ONE precedence: what a `CreateBackup` whose `TableName` names no table is
//! refused with when ANOTHER member of the same request is wrong too.
//!
//! The rule `crate::create_backup_table_name_form_refusal` owns — a table-naming member
//! outside the form a table name takes is refused by every rule it broke, at the lowerCamel
//! path with the value quoted — is about ONE member, and the refusal that states it counts
//! every other member's violation beside it rather than masking them: the name's clauses are
//! clauses of the same envelope as the backup NAME's, and the count a client reads violations
//! off is the total. This suite is the one place that is driven over a request breaking both
//! members at once, so a change that lets either member's clause stand alone fails here rather
//! than silently shortening the refusal a client reads.

use serde_json::json;

use crate::emulator::{call, emulator, error_code, message, validation_envelope};

/// The clause the table-name form states over the empty name, at the path the request
/// validator reports the member under.
fn name_clause(requirement: &str) -> String {
    format!("Value '' at 'tableName' failed to satisfy constraint: {requirement}")
}

#[tokio::test]
async fn the_name_form_is_counted_beside_the_other_member_it_broke() {
    let router = emulator();

    // `BackupName` declares its own bounds, which the validating walk reports
    // (`smithy_query(query="operation", operation="CreateBackup")` gives `BackupName`
    // `@length` 3..255, pattern `^[a-zA-Z0-9_.-]+$`), so a request breaking that member AND
    // the table name reports both members.
    let backup_name_floor = "Value 'ab' at 'backupName' failed to satisfy constraint: Member \
                             must have length greater than or equal to 3";
    let expected = validation_envelope(&[
        name_clause("Member must have length greater than or equal to 3"),
        name_clause("Member must satisfy regular expression pattern: [a-zA-Z0-9_.-]+"),
        backup_name_floor.to_string(),
    ]);
    let (status, body) = call(
        &router,
        "CreateBackup",
        json!({"TableName": "", "BackupName": "ab"}),
    )
    .await;
    assert_eq!(
        (status, error_code(&body).as_str(), message(&body).as_str()),
        (400, "ValidationException", expected.as_str()),
        "case \"an empty table name beside a backup name below its floor\": expected \
         {expected:?}, got {status} with {body}"
    );
}
