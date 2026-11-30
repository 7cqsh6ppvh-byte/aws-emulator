// SPDX-License-Identifier: CC0-1.0

//! How `CancelExportTask` refuses an export task id EC2 could have ISSUED that the account
//! holds no task under, driven over the wire the service actually speaks — `ec2Query`,
//! through the crate's shared [`super::ec2_query`] harness.
//!
//! The rule under test: such an id is refused HTTP 400 `InvalidExportTaskID.NotFound` with
//! the sentence EC2 words every unresolvable resource id in — fixed text `The `, ` '` and
//! `' does not exist` around the KIND of resource the id names and the id the request sent.
//! One id space carries both kinds of export task — "the ID returned by the
//! CreateInstanceExportTask and ExportImage operations"
//! (`CancelExportTaskRequest$ExportTaskId`) — so the kind the sentence names is read off the
//! id's own prefix: `export-instance-task` for an `export-i-` id, `export-image-task` for an
//! `export-ami-` one, each as the modelled `ResourceType` enum spells it
//! (`smithy_query(query="shape",shape="ResourceType")`, whose members include both).
//!
//! Rows differ along what the rule generalises over: which kind the id belongs to, which of
//! the two lengths EC2 mints a resource id in it carries, and the hexadecimal suffix itself —
//! so the one id a recording happens to name is one row among many rather than the
//! specification. The suite ends on the resolving leg, where a task the store DOES hold is
//! cancelled, so the refusal is one of ids that name nothing rather than of every id. The
//! sentences asserted here are written out as the recorded responses give them, never read
//! back out of the implementation.

use service_com_amazonaws_ec2_amazonec2 as ec2;

use ec2::state::EXPORT_TASK_STATE_ACTIVE;

use super::ec2_query::{call, error_code, error_message};

/// The Region every call here is signed for. An export task carries no Region member of its
/// own, so the Region only selects the ec2Query envelope.
const REGION: &str = "ap-southeast-2";

/// The status every refusal here carries: a fault of the REQUEST.
const REFUSAL_STATUS: u16 = 400;

/// The code EC2 answers for an export task id it read but holds no task under.
const INVALID_EXPORT_TASK_ID_NOT_FOUND: &str = "InvalidExportTaskID.NotFound";

/// The `ResourceType` member naming an instance export task, the kind an `export-i-` id
/// belongs to.
const EXPORT_INSTANCE_TASK: &str = "export-instance-task";

/// The `ResourceType` member naming an image export task, the kind an `export-ami-` id
/// belongs to.
const EXPORT_IMAGE_TASK: &str = "export-image-task";

/// One `(key, value)` request parameter.
fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

/// Every `(case, id, kind)` row: both kinds of export task id, in both lengths EC2 mints a
/// resource id in, with distinct hexadecimal suffixes.
fn unresolvable_rows() -> Vec<(&'static str, &'static str, &'static str)> {
    vec![
        (
            "an instance export task id in the long form",
            "export-i-0123456789abcdef0",
            EXPORT_INSTANCE_TASK,
        ),
        (
            "an instance export task id in the short form",
            "export-i-feedface",
            EXPORT_INSTANCE_TASK,
        ),
        (
            "another instance export task id",
            "export-i-00000000000000abc",
            EXPORT_INSTANCE_TASK,
        ),
        (
            "an image export task id in the long form",
            "export-ami-0fedcba987654321f",
            EXPORT_IMAGE_TASK,
        ),
        (
            "an image export task id in the short form",
            "export-ami-0badc0de",
            EXPORT_IMAGE_TASK,
        ),
        (
            "another image export task id",
            "export-ami-123456789abcdef00",
            EXPORT_IMAGE_TASK,
        ),
    ]
}

/// The rule: an id of either kind that the account holds no task under is refused with EC2's
/// code and the sentence naming that kind and the id the request sent.
#[tokio::test]
async fn an_export_task_id_naming_no_task_is_refused_with_its_own_kind() {
    let (router, engine) = super::ec2_query::emulator();

    for (case, export_task_id, kind) in unresolvable_rows() {
        // The row claims the id is one EC2 could have issued, so the crate's own reader of
        // that form has to agree: otherwise the answer would be `InvalidID` instead.
        assert!(
            ec2::ops::cancel_export_task::export_task_id_is_well_formed(export_task_id),
            "case {case:?}: {export_task_id} must read as an id EC2 could have issued"
        );
        let (status, body) = call(
            &router,
            REGION,
            "CancelExportTask",
            &[p("ExportTaskId", export_task_id)],
        )
        .await;
        assert_eq!(
            status, REFUSAL_STATUS,
            "case {case:?}: expected HTTP {REFUSAL_STATUS}, got {status} with body {body}"
        );
        let code = error_code(&body);
        assert_eq!(
            code, INVALID_EXPORT_TASK_ID_NOT_FOUND,
            "case {case:?}: expected {INVALID_EXPORT_TASK_ID_NOT_FOUND}, got {code:?} with \
             body {body}"
        );
        let message = error_message(&body);
        let expected = format!("The {kind} ID '{export_task_id}' does not exist");
        assert_eq!(
            message, expected,
            "case {case:?}: expected the refusal {expected:?}, got {message:?}"
        );
    }

    let stored = {
        let store = engine.state::<ec2::state::ComAmazonawsEc2Amazonec2State>();
        let guard = store.lock();
        guard.export_tasks.len() + guard.export_image_tasks.len()
    };
    assert_eq!(
        stored, 0,
        "a refused cancel stores nothing, so the account still holds no export task, got \
         {stored} stored"
    );
}

/// The resolving leg of the same rule: an id the store DOES hold a task under is cancelled
/// rather than refused, so the sentence above answers ids that name nothing only.
#[tokio::test]
async fn an_export_task_the_store_holds_is_cancelled_rather_than_refused() {
    let (router, engine) = super::ec2_query::emulator();
    let seeded =
        super::fpga_image_tasks_and_volume_io::seed_export_task(&engine, EXPORT_TASK_STATE_ACTIVE);

    let (status, body) = call(
        &router,
        REGION,
        "CancelExportTask",
        &[p("ExportTaskId", &seeded)],
    )
    .await;
    assert_eq!(
        status, 200,
        "cancelling the seeded {seeded}: expected HTTP 200, got {status} with body {body}"
    );
}
