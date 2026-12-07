// SPDX-License-Identifier: CC0-1.0

//! Amazon Comprehend Medical's published default-quota catalog.

use super::*;

/// One PER-OPERATION quota of this service: a measure published for ONE operation of the
/// service's API.
///
/// This service publishes the class as `<measure> for the <Api> operation`, with the
/// window the measure is counted over stated in the quota's own name, so the rows carry no
/// `Period` or `UsageMetric` block. The SENTENCE the service publishes for such a row is
/// that same name read as a statement of the maximum — `The maximum <measure> for the
/// <Api> operation.` — so the measure's leading word is lower case there. Every member of
/// such a row but the measure, the operation's own name and the value is the same across the
/// class, so one constructor fills them and two rows of the class cannot drift apart.
fn per_operation_quota(code: &str, measure: &str, api_name: &str, value: f64) -> QuotaRow {
    let name = format!("{measure} for the {api_name} operation");
    quota(name.clone(), value)
        .code(code)
        .describe(&sentence(&name))
}

/// The sentence this service publishes for a per-operation quota `name`: the name read as a
/// statement of the maximum it bounds.
///
/// The name states the measure mid-sentence, so its leading word is lower case there while
/// the name itself opens with it capitalised.
fn sentence(name: &str) -> String {
    let mut characters = name.chars();
    let plane = match characters.next() {
        Some(leading) => leading
            .to_lowercase()
            .chain(characters)
            .collect::<String>(),
        None => String::new(),
    };
    format!("The maximum {plane}.")
}

/// One per-operation REQUEST-rate quota: the transactions per second this service serves
/// calls of that one operation at.
fn transactions_per_second(code: &str, api_name: &str, per_second: f64) -> QuotaRow {
    per_operation_quota(code, "Transactions per second (TPS)", api_name, per_second)
}

/// One per-operation TEXT-rate quota: the characters per second this service accepts for
/// that one operation, which is how it publishes the throughput of its synchronous
/// inference operations.
fn characters_per_second(code: &str, api_name: &str, per_second: f64) -> QuotaRow {
    per_operation_quota(code, "Characters per second (CPS)", api_name, per_second)
}

/// Amazon Comprehend Medical's published default-quota catalog.
///
/// SOURCE: the recorded default-quota listing of the `comprehendmedical` service code,
/// which states which quota each `QuotaCode` names and the facts published under it —
/// including the sentence it publishes for the per-operation class, which is why every row
/// built by [`per_operation_quota`] carries one.
///
/// Every row is published under the `L-` code AWS mints for it, in code order. The rest
/// of that listing's codes name operations and measures no source available here states,
/// and a code identifies ONE quota, so those rows are left to the default-quota-set gap
/// rather than published under a guessed binding, the way
/// [`super::access_analyzer_quotas`] leaves the rest of that service's catalog.
///
/// That listing names one further plane of this service — the maximum size, in UTF-8
/// characters, of a document the synchronous entity-detection operation accepts
/// (`L-534E8C6D`, published as a hard limit) — without its limit or the unit it is
/// published in. Neither is the class's: every other row of the class is a RATE, so there
/// is no sibling figure to carry, and a limit chosen here would be one this service
/// contradicts. The plane is therefore published under no row until its own figures can be
/// sourced, the way [`super::quicksight_quotas`] leaves the retention plane whose figure
/// that service's own listing contradicts.
pub(in crate::state) fn comprehendmedical_quotas() -> Vec<QuotaRow> {
    vec![
        // The two SNOMED CT inference-job operations are published at the same rate, the
        // one that STARTS a job as not adjustable.
        transactions_per_second("L-23625ADE", "StartSNOMEDCTInferenceJob", 5.0).fixed(),
        // The synchronous ICD-10-CM inference operation is published as a TEXT rate
        // instead: characters per second rather than calls per second.
        characters_per_second("L-2D8DD360", "InferICD10CM", 40000.0),
        transactions_per_second("L-3645AB89", "StopSNOMEDCTInferenceJob", 5.0),
        // The PHI detection job plane, published as adjustable.
        transactions_per_second("L-63264B74", "StartPHIDetectionJob", 5.0),
        // The RxNorm plane: the rate the job-stopping operation is served at, and the
        // TEXT rate of the synchronous inference operation of the same ontology.
        transactions_per_second("L-6E23E26F", "StopRxNormInferenceJob", 5.0),
        characters_per_second("L-EBC89551", "InferRxNorm", 40000.0),
    ]
}
