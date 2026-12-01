// SPDX-License-Identifier: CC0-1.0

//! What a resource AMAZON S3 TABLES refused reports on its `CREATE_FAILED` event, end to end
//! over the awsQuery wire.
//!
//! RULE under test: **a resource provider reports a refused call as the exception its SDK
//! raised — the owning service's own sentence followed by that SDK's diagnostic of the call,
//! naming the service as its SDK names it and the HTTP status that service answered beside the
//! id of the call and the attempts the SDK made at it — so the failure is attributed to the
//! service that refused it, whatever type of that service failed and whichever of its calls was
//! refused.**
//!
//! Why it matters: a client triaging a failed deployment reads the failed resource's
//! `ResourceStatusReason` and recovers from it which service refused the call and with what
//! HTTP status. A reason carrying only CloudFormation's own wrapper around the sentence leaves
//! both unrecoverable, so a failed table bucket cannot be told from a provider that never got
//! as far as the call.
//!
//! The rows differ along what the rule generalises over: WHICH unacceptable name the
//! declaration carried — one that opens with a hyphen, one that closes with a hyphen and one
//! shorter than the minimum that member admits (`CreateTableBucket$name` is a
//! `TableBucketName`, `@length(min: 3, max: 63)` with pattern `^[0-9a-z-]*$`, and S3 Tables
//! holds a name to beginning and ending with an alphanumeric besides) — each refused by the
//! owning service itself rather than by anything CloudFormation judged.

use crate::harness::{
    assert_sdk_diagnostic_with_attempts, failed_resource_reason, quoted_and_class,
    settled_stack_status, REGION,
};
use crate::stack_lifecycle::{create_stack, router};

/// The SDK's own name for Amazon S3 Tables, as the exception its SDK raises states it: that
/// model's own `sdkId`.
const S3TABLES_SERVICE: &str = "S3Tables";

/// The status S3 Tables answers a name it will not accept with — the `httpError` of the fault
/// its model declares for a refused request.
const REFUSED_STATUS: u16 = 400;

/// The status a resource its provider could not create records.
const CREATE_FAILED: &str = "CREATE_FAILED";

/// The `StackStatus` a create whose resource an owning service refused settles on, the
/// default `OnFailure=ROLLBACK` removing what the create had made.
const ROLLED_BACK: &str = "ROLLBACK_COMPLETE";

/// The class a refusal of the REQUEST falls in (a value of the model's `HandlerErrorCode`
/// enum).
const INVALID_REQUEST: &str = "InvalidRequest";

/// A fragment of the sentence S3 Tables itself words for a bucket name it will not accept,
/// which the quoted exception must carry ahead of its SDK's diagnostic.
const SENTENCE: &str = "bucket name isn't valid";

/// One row: the declared table bucket name the owning service refuses.
struct Row {
    case: &'static str,
    stack: &'static str,
    name: &'static str,
}

const LOGICAL_ID: &str = "Tables";

const ROWS: &[Row] = &[
    Row {
        case: "a name that opens with a hyphen",
        stack: "s3tables-diag-opens",
        name: "-opens-with-a-hyphen",
    },
    Row {
        case: "a name that closes with a hyphen",
        stack: "s3tables-diag-closes",
        name: "closes-with-a-hyphen-",
    },
    Row {
        case: "a name shorter than the minimum the member admits",
        stack: "s3tables-diag-short",
        name: "ab",
    },
];

/// The template a row deploys: one table bucket, under the name the row declares.
fn template(name: &str) -> String {
    serde_json::json!({
        "Resources": {
            "Tables": {
                "Type": "AWS::S3Tables::TableBucket",
                "Properties": {"TableBucketName": name},
            }
        }
    })
    .to_string()
}

#[tokio::test]
async fn a_refused_table_bucket_is_attributed_to_s3_tables() {
    for row in ROWS {
        let case = row.case;
        let router = router();
        let (status_code, created) =
            create_stack(&router, row.stack, &template(row.name), &[]).await;
        assert_eq!(
            status_code, 200,
            "case {case:?}: CreateStack must answer 200, got {status_code} {created}"
        );
        // The create's own failure and the rollback it owes are both on the stack's clock, so
        // what this waits for is the CONDITION: the stack reporting a status that is no
        // operation in flight.
        let settled = settled_stack_status(case, &router, REGION, row.stack).await;
        assert_eq!(
            settled, ROLLED_BACK,
            "case {case:?}: expected the refused create to roll the stack back, got \
             {settled:?}"
        );

        let reason = failed_resource_reason(
            case,
            &router,
            REGION,
            row.stack,
            LOGICAL_ID,
            CREATE_FAILED,
        )
        .await;
        let (quoted, class) = quoted_and_class(case, &reason);
        assert!(
            quoted.contains(SENTENCE),
            "case {case:?}: expected S3 Tables' own sentence carrying {SENTENCE:?}, got \
             {quoted:?}"
        );
        assert_eq!(
            class, INVALID_REQUEST,
            "case {case:?}: expected the {INVALID_REQUEST} class, got {class:?} in {reason:?}"
        );
        assert_sdk_diagnostic_with_attempts(case, &quoted, S3TABLES_SERVICE, REFUSED_STATUS);
    }
}
