// SPDX-License-Identifier: CC0-1.0

//! The REFERENCE CATALOGS Systems Manager publishes in every account and Region, read the
//! way a client reads them: `DescribeAvailablePatches` and
//! `DescribeEffectivePatchesForPatchBaseline` over the published patch catalogue, and
//! `GetInventorySchema` over the published inventory types.
//!
//! The rules under test:
//!
//! 1. A record of the published patch catalogue reports the data its VENDOR published for
//!    it: the catalogue's own stable id for the record, the article's title and its
//!    description prose, the article URL the Knowledge Base id addresses, the bulletin id the
//!    update went out under (the EMPTY id where no bulletin went out), the vendor, the
//!    product family, the language, and a release instant that is in the past of the read —
//!    at ten in the morning of the vendor's own time zone, which is an hour earlier in UTC
//!    inside daylight saving than outside it.
//! 2. `PatchStatus$ApprovalDate` is "the date the patch was approved (or will be approved if
//!    the status is `PENDING_APPROVAL`)", which is a date a RULE of the baseline works out
//!    from the patch's release date: a patch the baseline approves or rejects BY NAME is
//!    approved by no rule, so no approval date is reported for it, while a patch a rule
//!    selects carries the date that rule approves it on.
//! 3. `GetInventorySchema` reports every inventory type Systems Manager publishes, the patch
//!    ones included, each with the attribute list, the schema version and the attribute data
//!    types it publishes — so a client that enumerates the types to compose a patch
//!    inventory query finds them.
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` dispatches `POST /` with `X-Amz-Target: AmazonSSM.<Operation>`
//! through the multi-service router, and the catalogue is read through
//! `DescribeAvailablePatches` with `all/available_patches.rs`'s helpers. Nothing reaches into
//! the state struct.
//!
//! The tables span what each rule generalises over: records of five articles across four
//! product lines and both sides of the daylight-saving boundary, every deployment status a
//! baseline can give a patch, and inventory types the issue's reproduction did not cite
//! beside the one it did.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::available_patches::{all_patches, member, request};
use crate::parameter_store::{call, call_in_region, router, REGION};

/// The one operating system an effective-patch read applies to: "Applies to patch baselines
/// for Windows only" (`smithy_query(query="operation",
/// operation="DescribeEffectivePatchesForPatchBaseline")`).
const WINDOWS: &str = "WINDOWS";

/// Where the article a Knowledge Base id names is published: "the URL where more information
/// can be obtained about the patch" (`Patch$ContentUrl`), addressed by the digits of that id.
const KB_ARTICLE_URL: &str = "https://support.microsoft.com/en-us/kb/";

/// The vendor of the Windows catalogue (`Patch$Vendor`) and the family its operating-system
/// updates belong to (`Patch$ProductFamily`).
const WINDOWS_VENDOR: &str = "Microsoft";
const WINDOWS_PRODUCT_FAMILY: &str = "Windows";

/// "The language of the patch if it's language-specific" (`Patch$Language`) for an update
/// published once for every language.
const LANGUAGE_NEUTRAL: &str = "All";

/// The compliance level a baseline whose create named none assigns the patches it approves:
/// "The default value is `UNSPECIFIED`"
/// (`CreatePatchBaselineRequest$ApprovedPatchesComplianceLevel`).
const DEFAULT_COMPLIANCE_LEVEL: &str = "UNSPECIFIED";

/// One record the published catalogue holds, as the catalogue publishes it.
///
/// Source: the published Windows catalogue this crate seeds
/// (`src/state/published_windows_updates.rs`), whose records carry the vendor's own article
/// ids, titles, classifications, severities and release days.
struct Record {
    /// The article the record is published as (`Patch$KbNumber`).
    kb_number: &'static str,
    /// The product the record applies to (`Patch$Product`).
    product: &'static str,
    /// The catalogue's own id for the record (`Patch$Id`).
    id: &'static str,
    /// The title the vendor publishes for it (`Patch$Title`).
    title: &'static str,
    /// What kind of update it is (`Patch$Classification`).
    classification: &'static str,
    /// How the Microsoft Security Response Center rates it (`Patch$MsrcSeverity`).
    msrc_severity: &'static str,
    /// The instant the catalogue publishes its release at (`Patch$ReleaseDate`), in seconds
    /// since the Unix epoch.
    release_date: f64,
}

/// The records of the published catalogue the rows below check, spanning four product lines,
/// three classifications, two severities and release days on either side of the vendor time
/// zone's daylight-saving boundary (the November and the May/August days are inside it, so
/// their instants are an hour earlier in UTC than a standard-time day's would be).
const RECORDS: &[Record] = &[
    Record {
        kb_number: "KB5044030",
        product: "WindowsServer2025",
        id: "88879e50-8a32-4cef-ad64-bfe72d4b2d8f",
        title: "2024-10 Cumulative Update for .NET Framework 3.5 and 4.8.1 for Microsoft \
                server operating system version 24H2 for x64 (KB5044030)",
        classification: "SecurityUpdates",
        msrc_severity: "Critical",
        release_date: 1_730_480_400.0,
    },
    Record {
        kb_number: "KB5006364",
        product: "WindowsServer2022",
        id: "2beefd72-9bae-4e75-8e85-70de0fd7bf12",
        title: "2021-11 Cumulative Update for .NET Framework 3.5 and 4.8 for Microsoft \
                server operating system version 21H2 for x64 (KB5006364)",
        classification: "Updates",
        msrc_severity: "Unspecified",
        release_date: 1_636_480_800.0,
    },
    Record {
        kb_number: "KB976932",
        product: "Windows7",
        id: "69e38aa3-5145-449f-ac7e-f01c3209d9cf",
        title: "Windows 7 Service Pack 1 (KB976932)",
        classification: "ServicePacks",
        msrc_severity: "Unspecified",
        release_date: 1_306_861_200.0,
    },
    Record {
        kb_number: "KB976932",
        product: "WindowsServer2008R2",
        id: "977e0595-42da-4b87-8444-f692ae55155d",
        title: "Windows Server 2008 R2 Service Pack 1 for x64-based Systems (KB976932)",
        classification: "ServicePacks",
        msrc_severity: "Unspecified",
        release_date: 1_306_861_200.0,
    },
    Record {
        kb_number: "KB972455",
        product: "Windows7",
        id: "11689671-f219-4480-bcd5-d2d4dbd5a6b6",
        title: "Windows Server Update Services 3.0 SP2 (KB972455)",
        classification: "ServicePacks",
        msrc_severity: "Unspecified",
        release_date: 1_251_219_600.0,
    },
    Record {
        kb_number: "KB2032276",
        product: "Windows7",
        id: "4a56e378-4c48-4284-abb0-a36028f5dbde",
        title: "Security Update for Windows 7 for x64-based Systems (KB2032276)",
        classification: "Updates",
        msrc_severity: "Unspecified",
        release_date: 1_279_040_400.0,
    },
];

/// The article URL the Knowledge Base id `kb_number` addresses.
fn article_url(kb_number: &str) -> String {
    format!("{KB_ARTICLE_URL}{}", kb_number.trim_start_matches("KB"))
}

/// `CreatePatchBaseline` at [`REGION`]'s endpoint, asserting it succeeded and returning the
/// `BaselineId` it minted.
async fn create_baseline(router: &MultiServiceRouter, case: &str, body: &Value) -> String {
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
    response["EffectivePatches"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// RULE 1: every member a catalogue read reports for a published record is the vendor's own
/// published data for that record — its catalogue id, title, description, article URL,
/// bulletin id, vendor, family, language, classification, severity and release instant.
#[tokio::test]
async fn a_published_record_reports_the_data_its_vendor_published() {
    let router = router();

    for record in RECORDS {
        let case = format!("{} for {}", record.kb_number, record.product);
        let case = case.as_str();
        // The read a client narrows to one article, which is what `PATCH_ID` searches on.
        let published = all_patches(
            &router,
            case,
            &request(&[("PATCH_ID", &[record.kb_number])]),
        )
        .await;
        let reported = published
            .iter()
            .find(|patch| member(patch, "Id") == Some(record.id))
            .unwrap_or_else(|| {
                panic!(
                    "case {case}: the catalogue publishes the record {} under {}, got \
                     {published:?}",
                    record.title, record.id
                )
            });

        assert_eq!(
            (
                member(reported, "KbNumber"),
                member(reported, "Product"),
                member(reported, "Title"),
                member(reported, "Classification"),
                member(reported, "MsrcSeverity"),
            ),
            (
                Some(record.kb_number),
                Some(record.product),
                Some(record.title),
                Some(record.classification),
                Some(record.msrc_severity),
            ),
            "case {case}: expected the published record of {}, got {reported}",
            record.id
        );
        assert_eq!(
            member(reported, "ContentUrl"),
            Some(article_url(record.kb_number).as_str()),
            "case {case}: expected the article URL of {}, got {reported}",
            record.kb_number
        );
        assert_eq!(
            reported["ReleaseDate"].as_f64(),
            Some(record.release_date),
            "case {case}: expected the published release instant {}, got {reported}",
            record.release_date
        );
        assert_eq!(
            (
                member(reported, "Vendor"),
                member(reported, "ProductFamily"),
                member(reported, "Language"),
            ),
            (
                Some(WINDOWS_VENDOR),
                Some(WINDOWS_PRODUCT_FAMILY),
                Some(LANGUAGE_NEUTRAL),
            ),
            "case {case}: expected the vendor, family and language of the catalogue, got \
             {reported}"
        );
        // Each record carries the bulletin member, empty where no bulletin went out for it,
        // and the prose the vendor publishes for the article.
        assert!(
            member(reported, "MsrcNumber").is_some(),
            "case {case}: a Windows record carries the bulletin member, got {reported}"
        );
        let description = member(reported, "Description").unwrap_or_default();
        assert!(
            !description.trim().is_empty(),
            "case {case}: a published record carries its description prose, got {reported}"
        );
    }

    // The rows span more than one classification, severity and product line, so none of the
    // above is satisfied by one value the catalogue reports for every record.
    let mut classifications: Vec<&str> = RECORDS.iter().map(|row| row.classification).collect();
    classifications.sort_unstable();
    classifications.dedup();
    let mut products: Vec<&str> = RECORDS.iter().map(|row| row.product).collect();
    products.sort_unstable();
    products.dedup();
    assert!(
        classifications.len() > 1 && products.len() > 1,
        "the rows must span more than one classification and product, got \
         {classifications:?} and {products:?}"
    );
}

/// RULE 1, the part that holds of the WHOLE catalogue rather than of the records above: no
/// record's release instant lies in the future of the read, a Windows record's article URL is
/// the one its own Knowledge Base id addresses, and every record is described.
#[tokio::test]
async fn no_catalogue_record_is_released_in_the_future_or_misaddressed() {
    let router = router();

    /// The filters one read of the catalogue carries, as `(key, values)` pairs.
    type Filters = &'static [(&'static str, &'static [&'static str])];

    // Reads spanning the whole Windows catalogue, one product of it, and one of the
    // Microsoft applications.
    let rows: &[(&str, Filters)] = &[
        ("the Windows catalogue", &[]),
        ("one Windows product", &[("PRODUCT", &["Windows7"])]),
        (
            "a Microsoft application",
            &[("PATCH_SET", &["APPLICATION"]), ("PRODUCT", &["Office 2010"])],
        ),
    ];

    // The instant the read is made at bounds every release instant it may report: the
    // catalogue publishes what has been released, never what has not.
    let read_at = ::std::time::SystemTime::now()
        .duration_since(::std::time::SystemTime::UNIX_EPOCH)
        .expect("the clock is after the Unix epoch")
        .as_secs_f64();

    for (case, filters) in rows {
        let patches = all_patches(&router, case, &request(filters)).await;
        assert!(
            !patches.is_empty(),
            "case {case}: the read reports the catalogue's patches, got none"
        );
        for patch in &patches {
            let released = patch["ReleaseDate"].as_f64().unwrap_or_else(|| {
                panic!("case {case}: every record carries its release instant, got {patch}")
            });
            assert!(
                released <= read_at,
                "case {case}: expected a release instant at or before the read at {read_at}, \
                 got {released} in {patch}"
            );
            let description = member(patch, "Description").unwrap_or_default();
            assert!(
                !description.trim().is_empty(),
                "case {case}: every record is described, got {patch}"
            );
            let kb_number = member(patch, "KbNumber").unwrap_or_else(|| {
                panic!("case {case}: a Windows record names its article, got {patch}")
            });
            assert_eq!(
                member(patch, "ContentUrl"),
                Some(article_url(kb_number).as_str()),
                "case {case}: expected the article URL of {kb_number}, got {patch}"
            );
            assert!(
                member(patch, "MsrcNumber").is_some(),
                "case {case}: a Windows record carries the bulletin member, got {patch}"
            );
        }
    }
}

/// RULE 2: an approval DATE is a date a rule works out from the patch's release date, so a
/// patch a baseline names one by one carries none, while a patch a rule selects carries the
/// date that rule approves it on — whether that date has arrived or not.
#[tokio::test]
async fn only_a_rule_approval_reports_the_date_the_patch_is_approved_on() {
    let router = router();

    /// One row: how the baseline states what it approves, and the `(DeploymentStatus,
    /// whether an ApprovalDate is reported)` the record it is about must then carry.
    struct Row {
        case: &'static str,
        body: Value,
        status: &'static str,
        dated: bool,
    }

    // The article every row is about, and the product and classification its rules select.
    let article = "KB976932";
    let rule_filters = json!({ "PatchFilters": [
        { "Key": "PRODUCT", "Values": ["Windows7"] },
        { "Key": "CLASSIFICATION", "Values": ["ServicePacks"] },
    ]});
    let rows = [
        Row {
            case: "a patch the baseline approves by name",
            body: json!({ "ApprovedPatches": [article] }),
            status: "EXPLICIT_APPROVED",
            dated: false,
        },
        Row {
            case: "a patch the baseline rejects by name",
            body: json!({
                "ApprovedPatches": ["KB2999226"],
                "RejectedPatches": [article],
            }),
            status: "EXPLICIT_REJECTED",
            dated: false,
        },
        Row {
            case: "a patch a rule approves as soon as it is released",
            body: json!({
                "ApprovalRules": { "PatchRules": [{
                    "PatchFilterGroup": rule_filters.clone(),
                    "ApproveAfterDays": 0,
                }]},
            }),
            status: "APPROVED",
            dated: true,
        },
        Row {
            case: "a patch a rule approves after the longest window it may state",
            body: json!({
                "ApprovalRules": { "PatchRules": [{
                    "PatchFilterGroup": rule_filters.clone(),
                    "ApproveAfterDays": 360,
                }]},
            }),
            // The window is counted from the patch's own release date, which is long past,
            // so the date it approves the patch on has arrived too.
            status: "APPROVED",
            dated: true,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let mut body = row.body.clone();
        body["Name"] = json!(format!("Approval.Date.{index}"));
        body["OperatingSystem"] = json!(WINDOWS);
        let baseline = create_baseline(&router, case, &body).await;
        let entries = effective_patches(&router, case, &baseline).await;

        let about: Vec<&Value> = entries
            .iter()
            .filter(|entry| member(&entry["Patch"], "KbNumber") == Some(article))
            .collect();
        assert!(
            !about.is_empty(),
            "case {case}: the baseline makes the records of {article} effective, got \
             {entries:?}"
        );
        for entry in about {
            let status = &entry["PatchStatus"];
            assert_eq!(
                status["DeploymentStatus"].as_str(),
                Some(row.status),
                "case {case}: expected DeploymentStatus {}, got {entry}",
                row.status
            );
            assert_eq!(
                !status["ApprovalDate"].is_null(),
                row.dated,
                "case {case}: expected an ApprovalDate reported: {}, got {entry}",
                row.dated
            );
            // A patch the baseline approves carries the level it assigns approved patches,
            // whichever way it approved it.
            if row.status != "EXPLICIT_REJECTED" {
                assert_eq!(
                    status["ComplianceLevel"].as_str(),
                    Some(DEFAULT_COMPLIANCE_LEVEL),
                    "case {case}: expected the default compliance level, got {entry}"
                );
            }
        }
    }

    // The invariant over EVERY entry a rule selects, which the rows above check one article
    // of: the rule's window is counted from the patch's own release date, so each entry
    // carries the date that rule approves it on, and it is approved once that date has
    // arrived and due to be approved until then.
    let case = "every patch a windowed rule selects";
    let baseline = create_baseline(
        &router,
        case,
        &json!({
            "Name": "Approval.Date.Window",
            "OperatingSystem": WINDOWS,
            "ApprovalRules": { "PatchRules": [{
                "PatchFilterGroup": { "PatchFilters": [
                    { "Key": "PRODUCT", "Values": ["Windows7"] },
                ]},
                "ApproveAfterDays": 60,
            }]},
        }),
    )
    .await;
    let entries = effective_patches(&router, case, &baseline).await;
    assert!(
        !entries.is_empty(),
        "case {case}: the rule selects the product's patches, got none"
    );
    let now = ::std::time::SystemTime::now()
        .duration_since(::std::time::SystemTime::UNIX_EPOCH)
        .expect("the clock is after the Unix epoch")
        .as_secs_f64();
    for entry in &entries {
        let status = &entry["PatchStatus"];
        let approval_date = status["ApprovalDate"].as_f64().unwrap_or_else(|| {
            panic!("case {case}: a patch a rule selects carries its approval date, got {entry}")
        });
        let expected = if approval_date <= now {
            "APPROVED"
        } else {
            "PENDING_APPROVAL"
        };
        assert_eq!(
            status["DeploymentStatus"].as_str(),
            Some(expected),
            "case {case}: an approval date of {approval_date} against a read at {now} is \
             {expected}, got {entry}"
        );
    }
    // The window is shorter than the catalogue's own depth of monthly releases, so both
    // sides of that comparison are covered by the entries above.
    let pending = entries
        .iter()
        .filter(|entry| entry["PatchStatus"]["DeploymentStatus"] == json!("PENDING_APPROVAL"))
        .count();
    let approved = entries
        .iter()
        .filter(|entry| entry["PatchStatus"]["DeploymentStatus"] == json!("APPROVED"))
        .count();
    assert!(
        pending > 0 && approved > 0,
        "case {case}: the entries must span a patch whose approval date has arrived and one \
         whose has not, got {approved} approved and {pending} pending of {}",
        entries.len()
    );
}

/// RULE 3: the published inventory catalog carries the PATCH types a client composes a patch
/// inventory query from, each with the attribute list, version and data types Systems Manager
/// publishes for it — and the narrowed read of one type agrees with the whole catalog.
#[tokio::test]
async fn the_inventory_catalog_publishes_the_patch_types() {
    /// One row: the type, its published version, its attributes in order, and which of them
    /// carry numbers rather than text.
    struct Row {
        type_name: &'static str,
        version: &'static str,
        attributes: &'static [&'static str],
        numeric: &'static [&'static str],
    }

    // Source: the "Metadata collected by Systems Manager Inventory" tables of the AWS
    // Systems Manager User Guide — the patch compliance type, one record per patch the last
    // patch operation reported on, and the patch roll-up of that operation, whose counters
    // are numbers.
    let rows = &[
        Row {
            type_name: "AWS:PatchCompliance",
            version: "1.0",
            attributes: &[
                "Title",
                "KBId",
                "Classification",
                "Severity",
                "State",
                "InstalledTime",
            ],
            numeric: &[],
        },
        Row {
            type_name: "AWS:PatchSummary",
            version: "1.0",
            attributes: &[
                "PatchGroup",
                "BaselineId",
                "SnapshotId",
                "OwnerInformation",
                "InstalledCount",
                "InstalledOtherCount",
                "InstalledPendingRebootCount",
                "InstalledRejectedCount",
                "MissingCount",
                "FailedCount",
                "UnreportedNotApplicableCount",
                "NotApplicableCount",
                "OperationStartTime",
                "OperationEndTime",
                "OperationType",
                "RebootOption",
                "CriticalNonCompliantCount",
                "SecurityNonCompliantCount",
                "OtherNonCompliantCount",
                "ExecutionId",
                "ExecutionType",
                "ExecutionTime",
            ],
            numeric: &[
                "InstalledCount",
                "InstalledOtherCount",
                "InstalledPendingRebootCount",
                "InstalledRejectedCount",
                "MissingCount",
                "FailedCount",
                "UnreportedNotApplicableCount",
                "NotApplicableCount",
                "CriticalNonCompliantCount",
                "SecurityNonCompliantCount",
                "OtherNonCompliantCount",
            ],
        },
        // A type the issue's reproduction did not cite, which the catalog publishes beside
        // them with text attributes alone.
        Row {
            type_name: "AWS:WindowsUpdate",
            version: "1.0",
            attributes: &["HotFixId", "Description", "InstalledTime", "InstalledBy"],
            numeric: &[],
        },
    ];

    /// The `(Name, DataType)` pairs one reported schema carries, in order.
    fn attributes(schema: &Value) -> Vec<(String, String)> {
        schema["Attributes"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|attribute| {
                (
                    attribute["Name"].as_str().unwrap_or_default().to_string(),
                    attribute["DataType"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                )
            })
            .collect()
    }

    let router = router();
    let (status, whole) = call(&router, "GetInventorySchema", &json!({})).await;
    assert_eq!(
        status, 200,
        "GetInventorySchema must report the published catalog, got {status} {whole}"
    );
    let catalog = whole["Schemas"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| panic!("a schema read reports Schemas, got {whole}"));

    for row in rows {
        let case = row.type_name;
        let expected: Vec<(String, String)> = row
            .attributes
            .iter()
            .map(|name| {
                let data_type = if row.numeric.contains(name) {
                    "NUMBER"
                } else {
                    "STRING"
                };
                ((*name).to_string(), data_type.to_string())
            })
            .collect();

        let published = catalog
            .iter()
            .find(|schema| schema["TypeName"] == json!(row.type_name))
            .unwrap_or_else(|| {
                panic!("case {case}: the catalog must publish {case}, got {catalog:?}")
            });
        assert_eq!(
            (published["Version"].as_str(), attributes(published)),
            (Some(row.version), expected.clone()),
            "case {case}: expected the published schema of {case}, got {published}"
        );

        // The read a client narrows to that one type agrees with the catalog walk.
        let (status, narrowed) =
            call(&router, "GetInventorySchema", &json!({ "TypeName": case })).await;
        assert_eq!(
            status, 200,
            "case {case}: a narrowed schema read must succeed, got {status} {narrowed}"
        );
        let reported = narrowed["Schemas"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| panic!("case {case}: a schema read reports Schemas, got {narrowed}"));
        assert_eq!(
            reported.len(),
            1,
            "case {case}: a read naming one type reports that one schema, got {reported:?}"
        );
        assert_eq!(
            (reported[0]["Version"].as_str(), attributes(&reported[0])),
            (Some(row.version), expected),
            "case {case}: the narrowed read reports what the catalog does, got {}",
            reported[0]
        );
    }

    // The rows carry both data types, so none of the above is satisfied by one type the
    // service reports for every attribute of every schema.
    assert!(
        rows.iter().any(|row| !row.numeric.is_empty())
            && rows.iter().any(|row| row.numeric.is_empty()),
        "the rows must span an attribute that carries a number and one that carries text"
    );
}
