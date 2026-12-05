// SPDX-License-Identifier: CC0-1.0

//! A PROBE of the EMRFS write whose KEY the account does not hold: the write does not happen,
//! and the step says so.
//!
//! THE RULE: what the cluster's own filesystem over Amazon S3 writes carries the server-side
//! encryption its security configuration selected, and that write is a real `PutObject` the
//! store authorizes — so a configuration naming an AWS KMS key the account holds nothing under
//! leaves the object unwritten and the step short of completion, never a completion for a write
//! the store did not take. The suite that owns the rule for the keys the account DOES hold is
//! [`crate::step_emrfs_shell_writes`]; this is its negative control, kept apart because it
//! mounts no AWS KMS at all.

use serde_json::{json, Value};

use crate::spark_step_application::{drained, emr_ok, emulator, object, s3, BUCKET};
use crate::step_hadoop_mapreduce_tools::launch_command_step;

/// A key ARN of the shape a client names one by, which this emulator's AWS KMS holds nothing
/// under: nothing created it.
const ABSENT_KEY: &str =
    "arn:aws:kms:us-east-1:000000000000:key/00000000-0000-4000-8000-000000000000";

/// The security configuration the probe's cluster is launched with.
const CONFIGURATION: &str = "probe-absent-key";

/// The key the step's script writes through the cluster's own filesystem.
const EMRFS_KEY: &str = "absent-key/emrfs/body";

/// The script the step submits: one write through the cluster's filesystem, whose status is the
/// status the step ends in.
fn script() -> String {
    format!(
        "printf probe-body > /tmp/body\n\
         hadoop fs -put /tmp/body s3://{BUCKET}/{EMRFS_KEY}\n"
    )
}

#[tokio::test]
async fn an_emrfs_write_under_a_key_the_account_does_not_hold_does_not_happen() {
    let router = emulator();
    let (status, answered) = s3(&router, "PUT", &format!("/{BUCKET}"), &[]).await;
    assert!(
        (200..300).contains(&status),
        "CreateBucket must succeed, got {status} {}",
        String::from_utf8_lossy(&answered)
    );
    emr_ok(
        &router,
        "CreateSecurityConfiguration",
        json!({
            "Name": CONFIGURATION,
            "SecurityConfiguration": json!({
                "EncryptionConfiguration": {
                    "EnableAtRestEncryption": true,
                    "AtRestEncryptionConfiguration": {
                        "S3EncryptionConfiguration": {
                            "EncryptionMode": "SSE-KMS",
                            "AwsKmsKey": ABSENT_KEY,
                        }
                    }
                }
            })
            .to_string(),
        }),
    )
    .await;

    let case = "a configuration naming a key the account does not hold";
    let cluster_id = launch_command_step(
        &router,
        case,
        &["bash".to_string(), "-c".to_string(), script()],
        Some(CONFIGURATION),
    )
    .await;
    let steps: Vec<Value> = drained(case, &router, &cluster_id).await;
    let step = steps
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: expected the submitted step back"));
    assert_eq!(
        step["Status"]["State"].as_str(),
        Some("FAILED"),
        "case {case:?}: a write the store did not take is no completion, got {step}"
    );
    let held = object(&router, EMRFS_KEY).await;
    assert_eq!(
        held, None,
        "case {case:?}: the object the write named is not in the store, got {held:?}"
    );
}
