// SPDX-License-Identifier: CC0-1.0

//! The PER-OPERATION quota class of `comprehendmedical`, and the sentences
//! `controltower` publishes for its governance limits, over the wire.
//!
//! THE RULE: for a `ServiceCode`, `ListAWSDefaultServiceQuotas` publishes one row per
//! `QuotaCode` AWS mints for that service, each row carrying the facts published under
//! THAT code — `QuotaName`, `Value`, `Unit`, `Adjustable`, `GlobalQuota` — and a
//! `Description` wherever AWS publishes a sentence for the quota. Where a service
//! publishes a whole CLASS of quotas under one wording, every row of the class carries
//! that wording with its own operation named in it, so no row of the class is served
//! sentenceless while its siblings carry one.
//!
//! Comprehend Medical publishes exactly such a class: `<measure> for the <Api>
//! operation`, where the measure is the transactions per second the operation is served
//! at or the characters per second it accepts — and the published sentence restates that
//! name as the maximum, `The maximum <measure> for the <Api> operation.`, with the
//! measure's leading word in lower case. The table below therefore spans the class rather
//! than one recorded row: both measures, rows published both ways round on `Adjustable`,
//! rates of 5 and of 40000, four operation families and codes this suite's issue never
//! cited beside those it did. Control Tower's three rows span the other half of the rule:
//! two near-identical concurrency planes plus a per-OU account limit, each with the
//! sentence published under its own code, and sentences from 60 to 330 characters.
//!
//! SOURCE for every expectation: the recorded `ListAWSDefaultServiceQuotas` response of
//! each service code (what `aws service-quotas list-aws-default-service-quotas
//! --service-code <code>` reports), the same source `src/state/quota_rows/` carries. That
//! table is the ANCHOR for the wording: the invariant test below derives the class sentence
//! from a row's own name, which is the catalog's rule, and the table is what pins the rule
//! to the sentences AWS publishes.
//!
//! The harness (`client`, `emulator`, `default_quotas_by_code`) is the one
//! `quota_workflow.rs` owns.

use serde_json::{json, Value};

use crate::quota_workflow::{client, default_quotas_by_code, emulator};

/// The modelled maximum length of `ServiceQuota$Description`
/// (`smithy_query(query="shape", shape="QuotaDescription")`: `@length 0..350`).
const MAX_DESCRIPTION_CHARS: usize = 350;

/// One published row: the quota as AWS publishes it under its own code.
struct Row {
    service_code: &'static str,
    quota_code: &'static str,
    quota_name: &'static str,
    value: f64,
    adjustable: bool,
    description: &'static str,
}

/// The rows this suite pins.
const ROWS: &[Row] = &[
    // The REQUEST-rate plane of the class, published for four of this service's job
    // operations — the SNOMED CT starter as a hard limit, the rest as adjustable.
    Row {
        service_code: "comprehendmedical",
        quota_code: "L-23625ADE",
        quota_name: "Transactions per second (TPS) for the StartSNOMEDCTInferenceJob operation",
        value: 5.0,
        adjustable: false,
        description: "The maximum transactions per second (TPS) for the StartSNOMEDCTInferenceJob \
                      operation.",
    },
    Row {
        service_code: "comprehendmedical",
        quota_code: "L-3645AB89",
        quota_name: "Transactions per second (TPS) for the StopSNOMEDCTInferenceJob operation",
        value: 5.0,
        adjustable: true,
        description: "The maximum transactions per second (TPS) for the StopSNOMEDCTInferenceJob \
                      operation.",
    },
    Row {
        service_code: "comprehendmedical",
        quota_code: "L-63264B74",
        quota_name: "Transactions per second (TPS) for the StartPHIDetectionJob operation",
        value: 5.0,
        adjustable: true,
        description: "The maximum transactions per second (TPS) for the StartPHIDetectionJob \
                      operation.",
    },
    Row {
        service_code: "comprehendmedical",
        quota_code: "L-6E23E26F",
        quota_name: "Transactions per second (TPS) for the StopRxNormInferenceJob operation",
        value: 5.0,
        adjustable: true,
        description: "The maximum transactions per second (TPS) for the StopRxNormInferenceJob \
                      operation.",
    },
    // The TEXT-rate plane of the same class: the synchronous inference operations are
    // published in characters per second rather than calls per second, at a figure four
    // orders of magnitude above the job rates.
    Row {
        service_code: "comprehendmedical",
        quota_code: "L-2D8DD360",
        quota_name: "Characters per second (CPS) for the InferICD10CM operation",
        value: 40_000.0,
        adjustable: true,
        description: "The maximum characters per second (CPS) for the InferICD10CM operation.",
    },
    Row {
        service_code: "comprehendmedical",
        quota_code: "L-EBC89551",
        quota_name: "Characters per second (CPS) for the InferRxNorm operation",
        value: 40_000.0,
        adjustable: true,
        description: "The maximum characters per second (CPS) for the InferRxNorm operation.",
    },
    // The SIZE plane of this class is published under no row: the recorded listing names
    // the plane without the limit or the unit it publishes, and the class's other rows are
    // rates, so there is no sibling figure to carry (see `GAP_CODE`).
    // Control Tower's two concurrency planes: named almost alike and measured alike, so
    // the sentence published under each code is what tells the account-scoped one from the
    // OU-scoped one.
    Row {
        service_code: "controltower",
        quota_code: "L-04D09B14",
        quota_name: "Concurrent account operations quota",
        value: 5.0,
        adjustable: true,
        description: "The maximum number of concurrent account operations that can be performed \
                      at the same time. Maximum: 10",
    },
    Row {
        service_code: "controltower",
        quota_code: "L-6579BCE4",
        quota_name: "Concurrent organization units (OUs) operations quota",
        value: 1.0,
        adjustable: false,
        description: "The maximum number of concurrent OU-related operations that can be \
                      performed at the same time.",
    },
    // The per-OU account limit, whose published sentence is the only place the consequence
    // of exceeding it is stated.
    Row {
        service_code: "controltower",
        quota_code: "L-E9464183",
        quota_name: "Number of accounts in a single OU quota",
        value: 1_000.0,
        adjustable: false,
        description: "The maximum number of AWS Control Tower managed accounts that can be \
                      present in one OU. If you add accounts beyond this limit, the OU \
                      registration process in AWS Control Tower cannot be performed. To learn \
                      more about the number of accounts per OU, review Regions and Stackset \
                      Limitations in the AWS Control Tower documentation.",
    },
];

/// The measures Comprehend Medical publishes its per-operation class under, as the quota
/// names open with them.
///
/// SOURCE: the recorded listing of the `comprehendmedical` service code, whose rows are
/// all of this shape.
const PER_OPERATION_MEASURES: &[&str] = &[
    "Transactions per second (TPS)",
    "Characters per second (CPS)",
];

/// The `(ServiceCode, QuotaCode, why)` triple this suite pins for CONSISTENCY while the
/// catalog still owes a row: AWS publishes a quota under this code — the document size the
/// `DetectEntities-v2` operation accepts, not adjustable, described as "The maximum
/// document size (UTF-8 characters) for the DetectEntities-v2 operation." — but its
/// published limit and the unit it is published in are stated nowhere available, and every
/// other row of its class is a RATE, so no sibling figure can stand in for them. The row is
/// OWED, and this triple is not a claim that the quota does not exist: what it pins is that
/// a code the catalog publishes nothing under is treated the same way by the listing and by
/// both single reads, so no client reads a limit this service contradicts. Publish the row
/// here, and in `ROWS`, the moment its own figures can be sourced.
const GAP_CODE: (&str, &str, &str) = (
    "comprehendmedical",
    "L-534E8C6D",
    "the document-size plane of this service, whose published limit and unit are stated \
     nowhere available and whose class publishes only rates",
);

/// The sentence the per-operation class publishes for `quota_name`: the name read as a
/// statement of the maximum it bounds, with the measure's leading word in lower case.
///
/// This is the catalog's own rule rather than a second source for the wording: `ROWS` is
/// what pins the rule to the sentences AWS publishes.
fn class_sentence(quota_name: &str) -> String {
    let mut characters = quota_name.chars();
    let plane = match characters.next() {
        Some(leading) => leading
            .to_lowercase()
            .chain(characters)
            .collect::<String>(),
        None => String::new(),
    };
    format!("The maximum {plane}.")
}

/// RULE: a published row reports the facts AWS publishes under its own code, the
/// `Description` included, through the listing and the single reads alike.
#[tokio::test]
async fn a_published_row_carries_the_sentence_aws_publishes_under_its_code() {
    let engine = emulator();
    let region = "eu-west-1";
    let caller = client(&engine, region);

    for row in ROWS {
        let case = format!("{}/{}", row.service_code, row.quota_code);
        let catalog = default_quotas_by_code(&caller, row.service_code).await;
        let listed = catalog.get(row.quota_code).unwrap_or_else(|| {
            panic!(
                "case {case}: the code must be published, got {:?}",
                catalog.keys().collect::<Vec<_>>()
            )
        });

        assert_eq!(
            (
                listed["QuotaName"].as_str(),
                listed["Value"].as_f64(),
                listed["Unit"].as_str(),
                listed["Adjustable"].as_bool(),
                listed["GlobalQuota"].as_bool(),
                listed["Description"].as_str(),
            ),
            (
                Some(row.quota_name),
                Some(row.value),
                Some("None"),
                Some(row.adjustable),
                Some(false),
                Some(row.description),
            ),
            "case {case}: expected the facts and the sentence AWS publishes under this code, got \
             {listed}"
        );
        assert!(
            row.description.chars().count() <= MAX_DESCRIPTION_CHARS,
            "case {case}: the modelled QuotaDescription is at most {MAX_DESCRIPTION_CHARS} \
             characters, got {}",
            row.description.chars().count()
        );
        assert_eq!(
            listed["QuotaArn"],
            json!(format!(
                "arn:aws:servicequotas:{region}::{}/{}",
                row.service_code, row.quota_code
            )),
            "case {case}: a default quota's ARN names the Region and no account, got {listed}"
        );

        // The single reads carry the same row: a client that resolves the code sees the
        // sentence a client that enumerates the service sees.
        let pair = json!({"ServiceCode": row.service_code, "QuotaCode": row.quota_code});
        for operation in ["GetAWSDefaultServiceQuota", "GetServiceQuota"] {
            let read = caller.ok(operation, pair.clone()).await["Quota"].clone();
            for member in ["QuotaName", "Value", "Unit", "Adjustable", "Description"] {
                assert_eq!(
                    read[member], listed[member],
                    "case {case}: {operation} must agree with the listing on {member}, got {read}"
                );
            }
        }
    }
}

/// RULE: every row of a class a service publishes under one wording carries that wording
/// with its own operation named in it — asserted over the WHOLE served catalog of the
/// service, so a row added to the class later cannot be served sentenceless.
#[tokio::test]
async fn every_row_of_the_per_operation_class_carries_the_class_sentence() {
    let engine = emulator();
    let caller = client(&engine, "us-west-2");

    let catalog = default_quotas_by_code(&caller, "comprehendmedical").await;
    let mut per_measure = vec![0_usize; PER_OPERATION_MEASURES.len()];

    for (code, quota) in &catalog {
        let case = format!("comprehendmedical/{code}");
        let name = quota["QuotaName"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case}: a row carries a name, got {quota}"));
        let measure = PER_OPERATION_MEASURES
            .iter()
            .position(|measure| name.starts_with(measure));
        let Some(measure) = measure else {
            panic!(
                "case {case}: this service publishes its quotas as one of \
                 {PER_OPERATION_MEASURES:?} for an operation, got {name:?}"
            );
        };
        per_measure[measure] += 1;

        assert!(
            name.ends_with(" operation"),
            "case {case}: a per-operation quota names the operation it bounds, got {name:?}"
        );
        assert_eq!(
            quota["Description"],
            json!(class_sentence(name)),
            "case {case}: expected the sentence this class publishes for {name:?}, got {quota}"
        );
    }

    // The class is exercised in both of its measures, so neither branch of the wording
    // rule is vacuous here.
    for (measure, published) in PER_OPERATION_MEASURES.iter().zip(&per_measure) {
        assert!(
            *published > 0,
            "case comprehendmedical: expected the catalog to publish the {measure:?} plane, got \
             {published} rows of it among {:?}",
            catalog.keys().collect::<Vec<_>>()
        );
    }
}

/// RULE: a published `Description` belongs to ONE quota of a service — the sentence tells
/// two near-identical quotas apart — and it is never served as the empty string the
/// modelled `@length 0..350` would otherwise allow.
#[tokio::test]
async fn a_published_sentence_belongs_to_one_quota_of_its_service() {
    let engine = emulator();
    let caller = client(&engine, "ap-south-1");

    for service_code in ["comprehendmedical", "controltower"] {
        let catalog = default_quotas_by_code(&caller, service_code).await;
        let mut seen: std::collections::BTreeMap<String, String> =
            std::collections::BTreeMap::new();

        for (code, quota) in &catalog {
            let case = format!("{service_code}/{code}");
            match &quota["Description"] {
                Value::String(sentence) => {
                    assert!(
                        !sentence.is_empty()
                            && sentence.chars().count() <= MAX_DESCRIPTION_CHARS,
                        "case {case}: a published sentence is non-empty and at most \
                         {MAX_DESCRIPTION_CHARS} characters, got {sentence:?}"
                    );
                    if let Some(first) = seen.insert(sentence.clone(), code.clone()) {
                        panic!(
                            "case {case}: a sentence belongs to one quota, but {first} publishes \
                             {sentence:?} too"
                        );
                    }
                }
                other => panic!(
                    "case {case}: this service publishes a sentence for every quota, got {other}"
                ),
            }
        }
    }
}

/// RULE: a code the catalog publishes NO row under reads the same way everywhere — absent
/// from the listing and refused alike by both single reads — while the service code itself
/// goes on serving the rest of its catalog. This is consistency, not completeness: the row
/// [`GAP_CODE`] names is still owed (see its comment), and serving it under a limit this
/// service contradicts would be worse than owing it.
#[tokio::test]
async fn a_code_the_catalog_publishes_no_row_under_reads_the_same_way_everywhere() {
    let engine = emulator();
    let caller = client(&engine, "us-east-1");

    let (service_code, quota_code, why) = GAP_CODE;
    let catalog = default_quotas_by_code(&caller, service_code).await;
    assert!(
        !catalog.contains_key(quota_code),
        "case {service_code}/{quota_code} ({why}): a code in the gap must not be published, got \
         {:?}",
        catalog.keys().collect::<Vec<_>>()
    );
    for row in ROWS.iter().filter(|row| row.service_code == service_code) {
        assert!(
            catalog.contains_key(row.quota_code),
            "case {service_code}: the service must still serve the rest of its published \
             catalog, but {} is absent from {:?}",
            row.quota_code,
            catalog.keys().collect::<Vec<_>>()
        );
    }

    for operation in ["GetAWSDefaultServiceQuota", "GetServiceQuota"] {
        let (status, error) = caller
            .refused(
                operation,
                json!({"ServiceCode": service_code, "QuotaCode": quota_code}),
            )
            .await;
        assert_eq!(
            (status, error.as_str()),
            (400, "NoSuchResourceException"),
            "case {service_code}/{quota_code} ({why}): {operation} must refuse a quota this \
             service does not publish"
        );
    }
}
