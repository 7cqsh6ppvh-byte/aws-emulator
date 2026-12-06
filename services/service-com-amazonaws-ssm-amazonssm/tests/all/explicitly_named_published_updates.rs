// SPDX-License-Identifier: CC0-1.0

//! What a patch baseline makes effective when it names patches ONE BY ONE, end to end:
//! `CreatePatchBaseline` persists a baseline's explicitly approved and rejected lists and
//! `DescribeEffectivePatchesForPatchBaseline` reports the published records those lists
//! name, each with the approval state the baseline gives it.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` ([`router`], [`call_in_region`]) dispatches `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` through the multi-service router, and the
//! catalogue the entries are checked against is read through `DescribeAvailablePatches`
//! with `all/available_patches.rs`'s helpers. Nothing reaches into the state struct.
//!
//! The rule under test: an entry of a baseline's `ApprovedPatches` or `RejectedPatches`
//! names a patch by an id its VENDOR publishes it under — for Windows, the Knowledge Base
//! article the update is published as or the security bulletin it is published through, the
//! accepted formats "for lists of approved patches and rejected patches"
//! (`smithy_query(query="doc", shape="CreatePatchBaselineRequest",
//! member="ApprovedPatches")`), beside the catalogue's own id for the record
//! (`Patch$Id`) — and the baseline makes EVERY record published under that id effective,
//! with `EXPLICIT_APPROVED` or `EXPLICIT_REJECTED` and the record the published catalogue
//! holds. The rows differ along the form of the id, how many records the catalogue
//! publishes under it, the case it is spelled in, which list names it, the compliance level
//! the baseline assigns, and the id that names no published update at all.
//!
//! The ids the rows name are entries of the published Windows catalogue
//! (`services/service-com-amazonaws-ssm-amazonssm/src/state/published_windows_updates.rs`,
//! whose records are the vendor's own published article ids, titles, bulletins and release
//! dates), among them updates no recorded read named.

use std::collections::BTreeSet;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::available_patches::{all_patches, member, request};
use crate::parameter_store::{call_in_region, router, REGION};

/// The one operating system an effective-patch read applies to: "Applies to patch baselines
/// for Windows only" (`smithy_query(query="operation",
/// operation="DescribeEffectivePatchesForPatchBaseline")`).
const WINDOWS: &str = "WINDOWS";

/// The compliance level a baseline whose create named none assigns the patches it approves:
/// "The default value is `UNSPECIFIED`"
/// (`CreatePatchBaselineRequest$ApprovedPatchesComplianceLevel`).
const DEFAULT_COMPLIANCE_LEVEL: &str = "UNSPECIFIED";

/// Where the article a Knowledge Base id names is published: "the URL where more
/// information can be obtained about the patch" (`Patch$ContentUrl`).
const KB_ARTICLE_URL: &str = "https://support.microsoft.com/en-us/kb/";

/// The vendor of the Windows catalogue (`Patch$Vendor`), and the product family its
/// operating-system updates belong to (`Patch$ProductFamily`).
const WINDOWS_VENDOR: &str = "Microsoft";
const WINDOWS_PRODUCT_FAMILY: &str = "Windows";

/// One row of the tables below: the id a baseline names, and the `(KbNumber, Product)` of
/// every record the published catalogue holds under it.
struct NamedRow {
    case: &'static str,
    named: &'static str,
    records: &'static [(&'static str, &'static str)],
}

/// The records the catalogue publishes under the bulletin that went out for the Server
/// Message Block server: one per product that bulletin covers.
const BULLETIN_RECORDS: &[(&str, &str)] = &[
    ("KB4012212", "Windows7"),
    ("KB4012213", "Windows8.1"),
    ("KB4012215", "Windows7"),
    ("KB4012216", "WindowsServer2012R2"),
    ("KB4012217", "WindowsServer2012"),
    ("KB4012606", "Windows10"),
];

/// Rows spanning the id forms a baseline names a published update by, how many records the
/// catalogue publishes under each, and the spelling it is named in.
const NAMED_ROWS: &[NamedRow] = &[
    NamedRow {
        case: "an article published for two products",
        named: "KB972455",
        records: &[
            ("KB972455", "Windows7"),
            ("KB972455", "WindowsServer2008R2"),
        ],
    },
    NamedRow {
        case: "an article published for two products and three architectures",
        named: "KB976932",
        records: &[
            ("KB976932", "Windows7"),
            ("KB976932", "WindowsServer2008R2"),
        ],
    },
    NamedRow {
        case: "an article named in lower case",
        named: "kb4493132",
        records: &[("KB4493132", "Windows7")],
    },
    NamedRow {
        case: "a bulletin covering several product lines",
        named: "MS17-010",
        records: BULLETIN_RECORDS,
    },
    NamedRow {
        case: "an article the catalogue publishes no update under",
        named: "KB9999999",
        records: &[],
    },
];

/// `CreatePatchBaseline` at [`REGION`]'s endpoint, asserting it succeeded and returning the
/// `BaselineId` it minted.
async fn create_baseline(
    router: &MultiServiceRouter,
    case: &str,
    body: &Value,
) -> String {
    let (status, response) = call_in_region(router, REGION, "CreatePatchBaseline", body).await;
    assert_eq!(
        status, 200,
        "case {case}: CreatePatchBaseline {body} must succeed, got {status} {response}"
    );
    response["BaselineId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: a create reports a BaselineId, got {response}"))
        .to_string()
}

/// The `EffectivePatches` of `baseline_id`, asserting the read succeeded.
async fn effective_patches(
    router: &MultiServiceRouter,
    case: &str,
    baseline_id: &str,
) -> Vec<Value> {
    let (status, response) = call_in_region(
        router,
        REGION,
        "DescribeEffectivePatchesForPatchBaseline",
        &json!({ "BaselineId": baseline_id }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case}: an effective-patch read of {baseline_id:?} must succeed, got {status} \
         {response}"
    );
    assert!(
        response["NextToken"].is_null(),
        "case {case}: the entries of this baseline fit one page, got {response}"
    );
    match response["EffectivePatches"].as_array() {
        Some(entries) => entries.clone(),
        // A baseline that makes nothing effective reports no entries at all, which is how
        // this protocol may spell an empty list.
        None => Vec::new(),
    }
}

/// The `(KbNumber, Product)` of every entry, which is what names one record of the
/// published catalogue.
fn reported_records(case: &str, entries: &[Value]) -> BTreeSet<(String, String)> {
    entries
        .iter()
        .map(|entry| {
            let patch = &entry["Patch"];
            let kb = member(patch, "KbNumber").unwrap_or_else(|| {
                panic!("case {case}: a Windows patch names its article, got {entry}")
            });
            let product = member(patch, "Product").unwrap_or_else(|| {
                panic!("case {case}: a patch names the product it applies to, got {entry}")
            });
            (kb.to_string(), product.to_string())
        })
        .collect()
}

/// The `(KbNumber, Product)` pairs a row expects.
fn expected_records(records: &[(&str, &str)]) -> BTreeSet<(String, String)> {
    records
        .iter()
        .map(|(kb, product)| ((*kb).to_string(), (*product).to_string()))
        .collect()
}

/// The deployment status of one entry.
fn deployment_status(case: &str, entry: &Value) -> String {
    entry["PatchStatus"]["DeploymentStatus"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: an effective patch reports a status, got {entry}"))
        .to_string()
}

/// A baseline that names published updates in its approved list makes EVERY record the
/// catalogue publishes under each named id effective, explicitly approved at the level the
/// baseline assigns the patches it approves — and makes nothing else effective, because a
/// baseline stating no filters and no rules is about the patches it named.
#[tokio::test]
async fn a_baseline_makes_the_published_updates_it_approves_by_name_effective() {
    let router = router();

    // The compliance level the baseline assigns rotates through the rows, so the level a
    // create states and the documented default are both covered.
    let levels = [None, Some("CRITICAL"), Some("MEDIUM")];
    for (index, row) in NAMED_ROWS.iter().enumerate() {
        let case = row.case;
        let level = levels[index % levels.len()];
        let mut body = json!({
            "Name": format!("Named.Approved.{index}"),
            "OperatingSystem": WINDOWS,
            "ApprovedPatches": [row.named],
        });
        if let Some(level) = level {
            body["ApprovedPatchesComplianceLevel"] = json!(level);
        }
        let baseline = create_baseline(&router, case, &body).await;
        let entries = effective_patches(&router, case, &baseline).await;

        assert_eq!(
            reported_records(case, &entries),
            expected_records(row.records),
            "case {case}: {:?} names the records the catalogue publishes under it, got \
             {entries:?}",
            row.named
        );
        for entry in &entries {
            assert_eq!(
                deployment_status(case, entry),
                "EXPLICIT_APPROVED",
                "case {case}: a patch the baseline approves by name is explicitly approved, \
                 got {entry}"
            );
            assert_eq!(
                entry["PatchStatus"]["ComplianceLevel"].as_str(),
                Some(level.unwrap_or(DEFAULT_COMPLIANCE_LEVEL)),
                "case {case}: it carries the level the baseline assigns approved patches, \
                 got {entry}"
            );
            assert!(
                entry["PatchStatus"]["ApprovalDate"].is_null(),
                "case {case}: a patch approved by NAME was approved by no rule, so no \
                 approval date is reported for it, got {entry}"
            );
        }

        // A READ: the same read answers the same way for a later caller.
        let again = effective_patches(&router, case, &baseline).await;
        assert_eq!(
            again, entries,
            "case {case}: a later caller is served the same entries"
        );
    }
}

/// The same ids name the same records in the REJECTED list, and a record a baseline rejects
/// by name is explicitly rejected: never approved, so it carries neither an approval date
/// nor the level the baseline assigns the patches it approves.
#[tokio::test]
async fn a_baseline_rejects_the_published_updates_it_names() {
    let router = router();

    for (index, row) in NAMED_ROWS.iter().enumerate() {
        let case = row.case;
        let baseline = create_baseline(
            &router,
            case,
            &json!({
                "Name": format!("Named.Rejected.{index}"),
                "OperatingSystem": WINDOWS,
                // A list that rejects patches cannot be the only one a baseline carries:
                // "Approved Patches and Approval Rule, at least one must be non empty", so
                // the approved list names an article of another product line, which no row
                // rejects.
                "ApprovedPatches": ["KB2999226"],
                "RejectedPatches": [row.named],
            }),
        )
        .await;
        let entries = effective_patches(&router, case, &baseline).await;

        let rejected: Vec<&Value> = entries
            .iter()
            .filter(|entry| deployment_status(case, entry) == "EXPLICIT_REJECTED")
            .collect();
        let reported: BTreeSet<(String, String)> = rejected
            .iter()
            .map(|entry| {
                let patch = &entry["Patch"];
                (
                    member(patch, "KbNumber").unwrap_or_default().to_string(),
                    member(patch, "Product").unwrap_or_default().to_string(),
                )
            })
            .collect();
        assert_eq!(
            reported,
            expected_records(row.records),
            "case {case}: {:?} rejects the records the catalogue publishes under it, got \
             {entries:?}",
            row.named
        );
        for entry in rejected {
            assert!(
                entry["PatchStatus"]["ApprovalDate"].is_null(),
                "case {case}: a rejected patch was never approved, got {entry}"
            );
            assert!(
                entry["PatchStatus"]["ComplianceLevel"].is_null(),
                "case {case}: a rejected patch carries no approval compliance level, got \
                 {entry}"
            );
        }
        // The article the approved list named is still explicitly approved beside them.
        let approved: BTreeSet<(String, String)> = entries
            .iter()
            .filter(|entry| deployment_status(case, entry) == "EXPLICIT_APPROVED")
            .map(|entry| {
                let patch = &entry["Patch"];
                (
                    member(patch, "KbNumber").unwrap_or_default().to_string(),
                    member(patch, "Product").unwrap_or_default().to_string(),
                )
            })
            .collect();
        assert_eq!(
            approved,
            expected_records(&[("KB2999226", "Windows8.1")]),
            "case {case}: the approved list still names its own record, got {entries:?}"
        );
    }
}

/// An effective entry reports the record the published catalogue holds — the same record
/// `DescribeAvailablePatches` reports for that patch — and the catalogue's own id for a
/// record names it back in a baseline's list.
#[tokio::test]
async fn an_effective_entry_reports_the_published_record_of_the_catalogue() {
    let router = router();

    // Rows spanning an update published through a bulletin, one published through none, and
    // a product line the issue's own reads did not name. A Windows record carries the
    // bulletin member either way: the bulletin id where one went out for it, and the EMPTY
    // id where none did.
    let rows: &[(&str, &str, &str)] = &[
        ("an update published through a bulletin", "KB4012215", "MS17-010"),
        ("an update published through none", "KB972455", ""),
        (
            "an update of another product line",
            "KB4012216",
            "MS17-010",
        ),
    ];

    for (case, kb, bulletin) in rows {
        let baseline = create_baseline(
            &router,
            case,
            &json!({
                "Name": format!("Published.Record.{kb}"),
                "OperatingSystem": WINDOWS,
                "ApprovedPatches": [kb],
            }),
        )
        .await;
        let entries = effective_patches(&router, case, &baseline).await;
        assert!(
            !entries.is_empty(),
            "case {case}: the catalogue publishes {kb} and the baseline names it"
        );

        // The SAME record, read through the catalogue read of this service: an effective
        // entry projects the published record rather than a second one of its own.
        let published = all_patches(&router, case, &request(&[("PATCH_ID", &[kb])])).await;
        for entry in &entries {
            let patch = &entry["Patch"];
            let id = member(patch, "Id")
                .unwrap_or_else(|| panic!("case {case}: a patch names itself, got {entry}"));
            let catalogued = published
                .iter()
                .find(|record| member(record, "Id") == Some(id))
                .unwrap_or_else(|| {
                    panic!("case {case}: {id} is a patch of the published catalogue, got \
                            {published:?}")
                });
            assert_eq!(
                patch, catalogued,
                "case {case}: the entry reports the published record of {id}"
            );
            // The members the vendor publishes for an article: its title names the article,
            // the content url addresses it, and the patch carries the vendor and the product
            // family of the catalogue it belongs to.
            let title = member(patch, "Title").unwrap_or_default();
            assert!(
                title.contains(kb),
                "case {case}: the published title names the article {kb}, got {title:?}"
            );
            assert_eq!(
                member(patch, "ContentUrl"),
                Some(format!("{KB_ARTICLE_URL}{}", kb.trim_start_matches("KB")).as_str()),
                "case {case}: the article is the one the Knowledge Base id names, got {patch}"
            );
            assert_eq!(
                (member(patch, "Vendor"), member(patch, "ProductFamily")),
                (Some(WINDOWS_VENDOR), Some(WINDOWS_PRODUCT_FAMILY)),
                "case {case}: the entry names the vendor and the family publishing it, got \
                 {patch}"
            );
            assert_eq!(
                member(patch, "MsrcNumber"),
                Some(*bulletin),
                "case {case}: the entry names the bulletin the update went out in, got {patch}"
            );

            // The catalogue's own id for the record names it back: a baseline naming that id
            // makes exactly that one record effective.
            let by_id = create_baseline(
                &router,
                case,
                &json!({
                    "Name": format!("Published.Record.By.Id.{}", &id[0..8]),
                    "OperatingSystem": WINDOWS,
                    "ApprovedPatches": [id],
                }),
            )
            .await;
            let named = effective_patches(&router, case, &by_id).await;
            assert_eq!(
                named.len(),
                1,
                "case {case}: the id {id} names one record of the catalogue, got {named:?}"
            );
            assert_eq!(
                named[0]["Patch"], *patch,
                "case {case}: the record the id names is the one the article's entry reported"
            );
            assert_eq!(
                deployment_status(case, &named[0]),
                "EXPLICIT_APPROVED",
                "case {case}: the baseline approves the record it named, got {:?}",
                named[0]
            );
        }
    }
}
