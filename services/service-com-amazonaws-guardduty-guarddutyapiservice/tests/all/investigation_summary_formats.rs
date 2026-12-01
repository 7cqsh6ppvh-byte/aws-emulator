// SPDX-License-Identifier: CC0-1.0

//! The TWO FORMATS one investigation's summary is served in, end to end over the wire
//! (the harness lives in the `detector_lifecycle` suite).
//!
//! The rule under test, asserted over a TABLE of investigations rather than over one
//! recorded call: "a summary of the investigation results as text … When you set
//! `SummaryFormat` to `STRUCTURED`, the summary is returned in `SummaryData` instead"
//! (`smithy_query(query="doc",shape="Investigation",member="Summary")`), and
//! `SummaryFormat` is "`STRING` – (Default) Returns the summary as text in `Summary`;
//! `STRUCTURED` – Returns a typed summary in `SummaryData`"
//! (`smithy_query(query="doc",shape="GetInvestigationRequest",member="SummaryFormat")`).
//! The two members are therefore ONE summary in two formats, so:
//!
//! 1. the format the request asks for is the one served, and only that one — the default
//!    and `STRING` serve `summary` and no `summaryData`, `STRUCTURED` serves
//!    `summaryData` and no `summary`;
//! 2. every value the structured summary reports — the finding type investigated, the
//!    findings analysed and their severity breakdown, the finding types they came from,
//!    the resources they affect, the pass's key observations, and the recommendations or
//!    countermeasures it offers — is STATED in the text summary of the same
//!    investigation, because the text is that structured summary rendered as text;
//! 3. and the text stays within the modelled 262,144 characters of
//!    `InvestigationSummaryText` and carries no markup.
//!
//! The rows differ along what the rule generalises over: how much evidence the pass
//! analysed (none, one finding, several over several resource types) and what kind of
//! subject the prompt resolved (the whole account, or one named finding — the two scopes
//! whose structured summaries report different members).

use serde_json::{json, Value};
use std::time::Duration;

use crate::detector_lifecycle::{all_finding_ids, call, investigation_detector, new_router, Router};
use crate::investigation_summary_report::opens_markup;
use service_com_amazonaws_guardduty_guarddutyapiservice::state::INVESTIGATION_RUNNING;

/// The modelled maximum of `InvestigationSummaryText`, the shape
/// `Investigation$Summary` targets (`len 0..262144`,
/// `smithy_query(shape="InvestigationSummaryText")`).
const SUMMARY_TEXT_MAX: usize = 262_144;

/// How long a poll may wait for the clock to end an analysis before the test gives up.
/// Generous on purpose: the loop ends on the CONDITION it looks for, never on a duration,
/// so a loaded host takes more attempts rather than a different outcome.
const ENDED_DEADLINE: Duration = Duration::from_secs(30);

/// How long the poll pauses between two reads.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The severity bands `SeverityBreakdown` counts the analysed findings into, as the wire
/// member that carries each band beside the `RiskLevel` member that names it
/// (`smithy_query(shape="SeverityBreakdown")`, `smithy_query(shape="RiskLevel")`).
const SEVERITY_BANDS: [(&str, &str); 5] = [
    ("critical", "Critical"),
    ("high", "High"),
    ("medium", "Medium"),
    ("low", "Low"),
    ("info", "Info"),
];

/// One row: what it exercises, the sample finding types the detector is given, and
/// whether the prompt names one of the findings those types produced (which is what makes
/// the pass finding-scoped rather than account-wide).
struct Row {
    case: &'static str,
    finding_types: &'static [&'static str],
    prompt_names_a_finding: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an account with no findings",
            finding_types: &[],
            prompt_names_a_finding: false,
        },
        Row {
            case: "one finding, investigated account-wide",
            finding_types: &["Recon:EC2/Portscan"],
            prompt_names_a_finding: false,
        },
        Row {
            case: "three findings over three resource types, investigated account-wide",
            finding_types: &[
                "AttackSequence:IAM/CompromisedCredentials",
                "Policy:S3/BucketAnonymousAccessGranted",
                "Impact:EC2/PortSweep",
            ],
            prompt_names_a_finding: false,
        },
        Row {
            case: "two findings, one of them named by the prompt",
            finding_types: &[
                "Backdoor:EC2/C&CActivity.B",
                "Discovery:S3/AnomalousBehavior",
            ],
            prompt_names_a_finding: true,
        },
    ]
}

/// Generate one sample finding per entry of `types`; an empty list generates none,
/// because `CreateSampleFindings` reads an empty `findingTypes` as "every supported type".
async fn create_samples(router: &Router, detector_id: &str, types: &[&str], case: &str) {
    if types.is_empty() {
        return;
    }
    let (status, body) = call(
        router,
        "POST",
        &format!("/detector/{detector_id}/findings/create"),
        Some(json!({"findingTypes": types})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: create-sample-findings expected 200, got {status} {body:?}"
    );
}

/// Initiate one investigation with `prompt` and return its id.
async fn initiate(router: &Router, detector_id: &str, prompt: &str, case: &str) -> String {
    let (status, body) = call(
        router,
        "POST",
        &format!("/detector/{detector_id}/investigation"),
        Some(json!({"triggerPrompt": prompt})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: create-investigation expected 200, got {status} {body:?}"
    );
    body["investigationId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected an investigationId, got {body:?}"))
        .to_string()
}

/// Read one investigation, with `query` appended to the request (the `summaryFormat` the
/// read asks for, or nothing at all).
async fn investigation(
    router: &Router,
    detector_id: &str,
    id: &str,
    query: &str,
    case: &str,
) -> Value {
    let (status, body) = call(
        router,
        "GET",
        &format!("/detector/{detector_id}/investigation/{id}{query}"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: get-investigation{query} expected 200, got {status} {body:?}"
    );
    body["investigation"].clone()
}

/// Read until the pass has ended, or until [`ENDED_DEADLINE`] has passed.
async fn ended(router: &Router, detector_id: &str, id: &str, case: &str) -> Value {
    let deadline = std::time::Instant::now() + ENDED_DEADLINE;
    loop {
        let got = investigation(router, detector_id, id, "", case).await;
        if got["status"] != json!(INVESTIGATION_RUNNING) {
            return got;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case {case:?}: the analysis never ended within {ENDED_DEADLINE:?}, last read {got}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// `count` with the noun that agrees with it — how every count in the text summary is
/// worded.
fn counted(count: i64, singular: &str, plural: &str) -> String {
    match count {
        1 => format!("1 {singular}"),
        count => format!("{count} {plural}"),
    }
}

/// Assert that `text` states `wanted`.
fn states(text: &str, wanted: &str, case: &str, what: &str) {
    assert!(
        text.contains(wanted),
        "case {case:?}: the text summary is the structured summary as text, so it must state the \
         {what} {wanted:?}, got {text:?}"
    );
}

#[tokio::test]
async fn the_text_summary_states_what_the_structured_summary_reports() {
    for Row {
        case,
        finding_types,
        prompt_names_a_finding,
    } in rows()
    {
        // A store per row, so one row's findings cannot explain another's summary.
        let router = new_router();
        let detector_id = investigation_detector(&router).await;
        create_samples(&router, &detector_id, finding_types, case).await;

        let prompt = match prompt_names_a_finding {
            false => "Investigate this account".to_string(),
            true => {
                let ids = all_finding_ids(&router, &detector_id, 50).await;
                let named = ids
                    .first()
                    .unwrap_or_else(|| panic!("case {case:?}: expected a finding to name"));
                format!("Investigate finding {named} in this account")
            }
        };
        let id = initiate(&router, &detector_id, &prompt, case).await;
        let _ = ended(&router, &detector_id, &id, case).await;

        // RULE 1: the format the request asks for is the one served, and only it.
        for (query, served, withheld) in [
            ("", "summary", "summaryData"),
            ("?summaryFormat=STRING", "summary", "summaryData"),
            ("?summaryFormat=STRUCTURED", "summaryData", "summary"),
        ] {
            let got = investigation(&router, &detector_id, &id, query, case).await;
            assert!(
                !got[served].is_null(),
                "case {case:?}: a read{query} serves {served}, got {got}"
            );
            assert!(
                got[withheld].is_null(),
                "case {case:?}: a read{query} serves {served} instead of {withheld}, got {got}"
            );
        }

        let text = investigation(&router, &detector_id, &id, "", case).await["summary"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let data = investigation(
            &router,
            &detector_id,
            &id,
            "?summaryFormat=STRUCTURED",
            case,
        )
        .await["summaryData"]
            .clone();

        // RULE 3: text, within the modelled length and carrying no markup.
        assert!(
            !text.is_empty() && text.chars().count() <= SUMMARY_TEXT_MAX,
            "case {case:?}: expected a summary within the modelled {SUMMARY_TEXT_MAX} characters, \
             got {} characters",
            text.chars().count()
        );
        for line in text.lines() {
            assert!(
                !opens_markup(line),
                "case {case:?}: the summary is served as text, so no line of it may open markup, \
                 got the line {line:?} in {text:?}"
            );
        }

        // RULE 2, member by member of the structured summary.
        if let Some(finding_type) = data["findingType"].as_str() {
            states(&text, finding_type, case, "investigated finding type");
        }

        let findings_summary = match data["accountAnalysis"].is_null() {
            false => data["accountAnalysis"]["findingsSummary"].clone(),
            true => data["organizationAnalysis"]["findingsSummary"].clone(),
        };
        if let Some(total) = findings_summary["totalFindings"].as_i64() {
            match total {
                0 => states(&text, "no findings", case, "finding count"),
                total => states(
                    &text,
                    &counted(total, "finding", "findings"),
                    case,
                    "finding count",
                ),
            }
        }
        for (member, band) in SEVERITY_BANDS {
            let found = findings_summary["severityBreakdown"][member]
                .as_i64()
                .unwrap_or_default();
            if found > 0 {
                states(&text, &format!("{found} {band}"), case, "severity band");
            }
        }
        for entry in findings_summary["topFindingTypes"]
            .as_array()
            .cloned()
            .unwrap_or_default()
        {
            let finding_type = entry["findingType"].as_str().unwrap_or_default();
            let found = entry["count"].as_i64().unwrap_or_default();
            states(
                &text,
                &format!("{finding_type} ({})", counted(found, "finding", "findings")),
                case,
                "analysed finding type",
            );
        }

        let affected = data["accountAnalysis"]["affectedResources"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        for resource in &affected {
            let identifier = resource["identifier"]
                .as_str()
                .or_else(|| resource["type"].as_str())
                .unwrap_or_default();
            let found = resource["findingCount"].as_i64().unwrap_or_default();
            states(
                &text,
                &format!("{identifier} ({})", counted(found, "finding", "findings")),
                case,
                "affected resource",
            );
        }
        if affected.is_empty() {
            // A summary with no account analysis reports the resources the findings
            // implicate as the pass's own observations, so those are what the text states.
            for observation in data["keyObservations"]["observations"]
                .as_array()
                .cloned()
                .unwrap_or_default()
            {
                states(
                    &text,
                    observation.as_str().unwrap_or_default(),
                    case,
                    "key observation",
                );
            }
        }

        for member in ["title", "narrative"] {
            if let Some(observed) = data["keyObservations"][member].as_str() {
                states(&text, observed, case, "key observation");
            }
        }

        for recommendation in data["recommendations"]
            .as_array()
            .cloned()
            .unwrap_or_default()
        {
            for member in ["title", "rationale", "priority"] {
                states(
                    &text,
                    recommendation[member].as_str().unwrap_or_default(),
                    case,
                    "recommendation",
                );
            }
        }
        for countermeasure in data["countermeasures"]
            .as_array()
            .cloned()
            .unwrap_or_default()
        {
            states(
                &text,
                countermeasure["defenseTactic"].as_str().unwrap_or_default(),
                case,
                "defensive tactic",
            );
            for action in countermeasure["actions"]
                .as_array()
                .cloned()
                .unwrap_or_default()
            {
                for member in ["title", "description", "priority"] {
                    states(
                        &text,
                        action[member].as_str().unwrap_or_default(),
                        case,
                        "countermeasure action",
                    );
                }
            }
        }
    }
}
