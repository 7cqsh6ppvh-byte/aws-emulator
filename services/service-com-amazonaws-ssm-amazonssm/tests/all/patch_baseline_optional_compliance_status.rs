// SPDX-License-Identifier: CC0-1.0

//! Which patch baselines carry an available-security-updates compliance status, and which
//! carry none at all.
//!
//! RULE: `AvailableSecurityUpdatesComplianceStatus` is a preference "specified when the
//! CreatePatchBaseline or UpdatePatchBaseline commands are run" and "Supported for Windows
//! Server managed nodes only" (`smithy_query(query="doc",
//! shape="CreatePatchBaselineRequest", member="AvailableSecurityUpdatesComplianceStatus")`).
//! So a WRITE of a baseline leaves behind the status it specified; where it specified none,
//! Patch Manager assigns one of its own accord for a baseline of the operating system the
//! preference is supported for, and assigns none at all for a baseline of any other operating
//! system. A read reports the member exactly when the baseline carries a status — so a client
//! that round-trips a baseline reads back what its write left and never acquires a preference
//! no write made.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` ([`router`], [`call_in_region`]) dispatches `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` through the multi-service router — and every read
//! follows a write, so nothing here can pass on a response that was not computed from
//! persisted state.
//!
//! The rows differ along what the rule generalises over: the operating system the baseline
//! applies to, which of the two statuses a write specifies, which write specifies it (the
//! create or the update), the Region the endpoint is, and the write that clears it.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::parameter_store::{call_in_region, router, REGION};

/// The two values `PatchComplianceStatus` declares (`smithy_query(query="shape",
/// shape="PatchComplianceStatus")`).
const STATUSES: [&str; 2] = ["COMPLIANT", "NON_COMPLIANT"];

/// The status Patch Manager assigns of its own accord to a baseline of the operating system
/// the preference is supported for, when the write specified none.
const ASSIGNED: &str = "NON_COMPLIANT";

/// The one `OperatingSystem` value naming Windows Server, which is the operating system the
/// preference is supported for.
const WINDOWS: &str = "WINDOWS";

/// Operating systems the preference is NOT supported for, from the modelled enum
/// (`smithy_query(query="shape", shape="OperatingSystem")`).
const OTHER_OPERATING_SYSTEMS: [&str; 3] = ["AMAZON_LINUX_2023", "UBUNTU", "MACOS"];

/// The member under test, as every patch-baseline operation names it.
const MEMBER: &str = "AvailableSecurityUpdatesComplianceStatus";

/// A patch id a create names among its approved patches, so a baseline satisfies "Approved
/// Patches and Approval Rule, at least one must be non empty".
const APPROVED_PATCH: &str = "KB2032276";

/// `CreatePatchBaseline` at `region`'s endpoint with `body`, answering the id it minted.
async fn created(router: &MultiServiceRouter, case: &str, region: &str, body: &Value) -> String {
    let (status, response) = call_in_region(router, region, "CreatePatchBaseline", body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: the create must be served, got {status} with {response}"
    );
    response["BaselineId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: a create reports a BaselineId, got {response}"))
        .to_string()
}

/// `GetPatchBaseline` at `region`'s endpoint for `baseline_id`.
async fn read(router: &MultiServiceRouter, case: &str, region: &str, baseline_id: &str) -> Value {
    let (status, response) = call_in_region(
        router,
        region,
        "GetPatchBaseline",
        &json!({ "BaselineId": baseline_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the read must be served, got {status} with {response}"
    );
    response
}

/// The body of a create of `name` for `operating_system`, carrying `status` when the row
/// specifies one.
fn create_body(name: &str, operating_system: &str, status: Option<&str>) -> Value {
    let mut body = json!({
        "Name": name,
        "OperatingSystem": operating_system,
        "ApprovedPatches": [APPROVED_PATCH],
    });
    if let Some(status) = status {
        body[MEMBER] = json!(status);
    }
    body
}

/// A baseline name for one row: the case with everything a name may not carry replaced
/// (`CreatePatchBaseline`'s `Name` pattern, `^[a-zA-Z0-9_\-.]{3,128}$`).
fn baseline_name(prefix: &str, case: &str) -> String {
    let case: String = case
        .chars()
        .map(|letter| if letter.is_ascii_alphanumeric() { letter } else { '-' })
        .collect();
    format!("{prefix}.{case}")
}

/// One row of the create table: the baseline one create writes, and the status a read of it
/// must then report.
struct CreateRow {
    case: String,
    operating_system: &'static str,
    region: &'static str,
    /// The status the create specifies, or `None` where it specifies none.
    specified: Option<&'static str>,
    /// The status the read must report, or `None` where it must report no such member.
    expected: Option<&'static str>,
}

/// RULE: a read reports the status the CREATE specified; where the create specified none, it
/// reports the one Patch Manager assigns for a Windows baseline and nothing at all for a
/// baseline of any other operating system.
#[tokio::test]
async fn a_read_reports_the_status_the_create_left_behind() {
    let router = router();

    let mut rows: Vec<CreateRow> = vec![
        CreateRow {
            case: "a Windows create that specifies none".to_string(),
            operating_system: WINDOWS,
            region: REGION,
            specified: None,
            expected: Some(ASSIGNED),
        },
        CreateRow {
            case: "a Windows create that specifies the other status".to_string(),
            operating_system: WINDOWS,
            region: REGION,
            specified: Some(STATUSES[0]),
            expected: Some(STATUSES[0]),
        },
        CreateRow {
            case: "a Windows create that specifies the assigned status itself".to_string(),
            operating_system: WINDOWS,
            region: "eu-central-1",
            specified: Some(ASSIGNED),
            expected: Some(ASSIGNED),
        },
    ];
    // Every operating system the preference is not supported for: a create that specifies
    // none leaves none, and one that specifies a status leaves what it specified.
    for operating_system in OTHER_OPERATING_SYSTEMS {
        rows.push(CreateRow {
            case: format!("a {operating_system} create that specifies none"),
            operating_system,
            region: REGION,
            specified: None,
            expected: None,
        });
        rows.push(CreateRow {
            case: format!("a {operating_system} create that specifies one"),
            operating_system,
            region: "ap-southeast-1",
            specified: Some(STATUSES[0]),
            expected: Some(STATUSES[0]),
        });
    }

    for CreateRow {
        case,
        operating_system,
        region,
        specified,
        expected,
    } in rows
    {
        let case = case.as_str();
        let name = baseline_name("Status", case);
        let body = create_body(&name, operating_system, specified);
        let baseline_id = created(&router, case, region, &body).await;
        let reported = read(&router, case, region, &baseline_id).await;
        assert_eq!(
            reported[MEMBER].as_str(),
            expected,
            "case {case:?}: expected the read to report {expected:?}, got {reported}"
        );
    }
}

/// One row of the update table: the baseline a create writes, the update that writes it
/// again, and the status a read must then report.
struct UpdateRow {
    case: &'static str,
    operating_system: &'static str,
    /// The status the create specifies, or `None` where it specifies none.
    specified: Option<&'static str>,
    /// The members the update carries.
    update: Value,
    /// The status the read must report, or `None` where it must report no such member.
    expected: Option<&'static str>,
}

/// RULE, the other write: an update specifies the status, leaves it alone, or — under
/// `Replace` — leaves what a create of that baseline's own operating system specifying none
/// would leave.
#[tokio::test]
async fn an_update_specifies_keeps_or_clears_the_status() {
    let router = router();

    let rows: Vec<UpdateRow> = vec![
        UpdateRow {
            case: "an update that specifies one where a Linux create specified none",
            operating_system: "AMAZON_LINUX_2023",
            specified: None,
            update: json!({ MEMBER: STATUSES[0] }),
            expected: Some(STATUSES[0]),
        },
        UpdateRow {
            case: "an update that specifies the other status",
            operating_system: "AMAZON_LINUX_2023",
            specified: Some(STATUSES[1]),
            update: json!({ MEMBER: STATUSES[0] }),
            expected: Some(STATUSES[0]),
        },
        UpdateRow {
            case: "an update that specifies none, which keeps the create's",
            operating_system: "AMAZON_LINUX_2023",
            specified: Some(STATUSES[1]),
            update: json!({ "Description": "a write that specifies no status" }),
            expected: Some(STATUSES[1]),
        },
        UpdateRow {
            case: "an update that specifies none where a Linux create specified none",
            operating_system: "UBUNTU",
            specified: None,
            update: json!({ "Description": "a write that specifies no status either" }),
            expected: None,
        },
        UpdateRow {
            case: "an update that specifies none on a Windows baseline",
            operating_system: WINDOWS,
            specified: None,
            update: json!({ "Description": "a write that specifies no status" }),
            expected: Some(ASSIGNED),
        },
        UpdateRow {
            case: "a replacing update of a Linux baseline that specifies none, which clears it",
            operating_system: "AMAZON_LINUX_2023",
            specified: Some(STATUSES[0]),
            update: json!({
                "Name": "Status.Replaced.Linux",
                "ApprovedPatches": [APPROVED_PATCH],
                "Replace": true,
            }),
            expected: None,
        },
        UpdateRow {
            case: "a replacing update of a Windows baseline that specifies none, which leaves \
                   the assigned one",
            operating_system: WINDOWS,
            specified: Some(STATUSES[0]),
            update: json!({
                "Name": "Status.Replaced.Windows",
                "ApprovedPatches": [APPROVED_PATCH],
                "Replace": true,
            }),
            expected: Some(ASSIGNED),
        },
        UpdateRow {
            case: "a replacing update that specifies one",
            operating_system: "AMAZON_LINUX_2023",
            specified: None,
            update: json!({
                "Name": "Status.Replaced.Set",
                "ApprovedPatches": [APPROVED_PATCH],
                "Replace": true,
                MEMBER: STATUSES[1],
            }),
            expected: Some(STATUSES[1]),
        },
    ];

    for UpdateRow {
        case,
        operating_system,
        specified,
        update,
        expected,
    } in rows
    {
        let name = baseline_name("Updated", case);
        let baseline_id = created(
            &router,
            case,
            REGION,
            &create_body(&name, operating_system, specified),
        )
        .await;
        let mut body = update.clone();
        body["BaselineId"] = json!(baseline_id);
        let (status, answered) =
            call_in_region(&router, REGION, "UpdatePatchBaseline", &body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the update must be served, got {status} with {answered}"
        );
        assert_eq!(
            answered[MEMBER].as_str(),
            expected,
            "case {case:?}: expected the update to answer {expected:?}, got {answered}"
        );
        let reported = read(&router, case, REGION, &baseline_id).await;
        assert_eq!(
            reported[MEMBER].as_str(),
            expected,
            "case {case:?}: expected the read to report {expected:?}, got {reported}"
        );
    }
}

/// RULE, over the baselines nobody wrote: a read of a baseline Systems Manager predefines
/// reports no status, because the preference is specified by a write and neither write was
/// ever run for one.
#[tokio::test]
async fn a_predefined_baseline_reports_no_status() {
    let router = router();

    for operating_system in [WINDOWS, "AMAZON_LINUX_2023", "UBUNTU"] {
        let case = format!("the baseline predefined for {operating_system}");
        let (status, answered) = call_in_region(
            &router,
            REGION,
            "GetDefaultPatchBaseline",
            &json!({ "OperatingSystem": operating_system }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: the default read must be served, got {status} with {answered}"
        );
        let baseline_id = answered["BaselineId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: a read reports a BaselineId, got {answered}"))
            .to_string();
        let reported = read(&router, &case, REGION, &baseline_id).await;
        assert_eq!(
            reported[MEMBER].as_str(),
            None,
            "case {case:?}: expected no status on a baseline nobody wrote, got {reported}"
        );
    }
}
