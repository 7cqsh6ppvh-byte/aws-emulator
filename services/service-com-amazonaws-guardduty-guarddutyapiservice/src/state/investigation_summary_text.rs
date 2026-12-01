// SPDX-License-Identifier: CC0-1.0

//! The TEXT summary of one investigation: `Investigation$Summary`.
//!
//! "A summary of the investigation results as text, up to 262,144 characters. … When
//! you set `SummaryFormat` to `STRUCTURED`, the summary is returned in `SummaryData`
//! instead" (`smithy_query(query="doc",shape="Investigation",member="Summary")`). The
//! two members are therefore ONE summary served in two formats, which is the rule this
//! module implements: the text below is rendered FROM the very
//! [`investigation_summary_data`] the structured format serves, so neither format can
//! report a finding count, a resource, an assessment or a recommended action the other
//! does not.
//!
//! It is the summary as TEXT — the structured form of it is what `SummaryData` carries —
//! so every part of it is a sentence about the pass: no headings, no bullet list and no
//! numbered list, nothing a reader has to parse as markup. The parts follow the
//! structured summary's own members: what was investigated, the findings the pass
//! analysed (`FindingsSummary`), the resources they affect (`AffectedResources`), the
//! assessment it reached (`KeyObservations`) and the actions it recommends
//! (`Recommendations` / `Countermeasures`). Every value in them is read off the stored
//! pass and nothing is narrated beyond it.

use super::*;

/// The modelled maximum of `InvestigationSummaryText`, the shape
/// `Investigation$Summary` targets (`len 0..262144`,
/// `smithy_query(shape="InvestigationSummaryText")`).
pub const SUMMARY_TEXT_MAX: usize = 262_144;

/// How many of the analysed finding types the text names one by one before it counts
/// the rest, so one account's summary cannot grow without bound as its findings do.
const NAMED_FINDING_TYPES: usize = 20;

/// How many of the affected resources the text names one by one. See
/// [`NAMED_FINDING_TYPES`].
const NAMED_RESOURCES: usize = 20;

/// How many recommended actions the text states one by one. The structured summary
/// takes up to 25 recommendations and up to 20 countermeasures
/// (`smithy_query(shape="Recommendations")`, `smithy_query(shape="Countermeasures")`),
/// which this bound sits inside.
const STATED_ACTIONS: usize = 20;

/// `Investigation$Summary` for one ended pass: the structured summary of that pass
/// ([`investigation_summary_data`]) rendered as text.
///
/// `prompt` is the `TriggerPrompt` the investigation was initiated with, and `account`
/// and `region` the environment it covered — the three facts the summary reports that
/// the structured summary does not carry itself, each taken from the investigation's own
/// record rather than from the request a read arrives on.
pub fn investigation_summary_text(
    analysis: &InvestigationAnalysis,
    scope: &InvestigationScopeRecord,
    prompt: &str,
    account: &str,
    region: &str,
) -> String {
    let data = investigation_summary_data(analysis, scope);
    let parts = [
        investigated_text(&data, scope, prompt, account, region),
        analysed_text(&data, analysis),
        affected_text(&data),
        assessment_text(&data, analysis),
        recommended_text(&data),
    ];
    clamped(parts.join("\n\n"), SUMMARY_TEXT_MAX)
}

/// What the pass investigated and the request it answered: the subject the scope
/// resolved, the environment the investigation covered, and the prompt it was initiated
/// with — which is what makes the summary THIS investigation's and not another's.
fn investigated_text(
    data: &crate::ops::types::InvestigationSummaryData,
    scope: &InvestigationScopeRecord,
    prompt: &str,
    account: &str,
    region: &str,
) -> String {
    let subject = match scope.investigation_type.as_str() {
        INVESTIGATION_TYPE_FINDING => format!(
            "the finding {}",
            scope.finding_id.as_deref().unwrap_or_default()
        ),
        INVESTIGATION_TYPE_ORGANIZATION => format!(
            "the findings of the {} of the organization administered by account {account}",
            counted(organization_accounts(data), "account", "accounts"),
        ),
        _ => format!("the findings of account {account}"),
    };
    let mut text = format!(
        "GuardDuty investigated {subject} in the {region} Region, in answer to the request \
         \"{prompt}\"."
    );
    // "For a FINDING investigation, the type of the finding that the investigation
    // analysed" — the one fact the structured summary states about the subject itself.
    if let Some(finding_type) = data.finding_type.as_deref() {
        text.push_str(&format!(" That finding reports {finding_type}."));
    }
    text
}

/// The findings the pass analysed: how many, how they fall across GuardDuty's severity
/// bands and which finding types they came from — the `FindingsSummary` of whichever
/// analysis the summary carries, and the one finding itself for a finding-scoped pass.
fn analysed_text(
    data: &crate::ops::types::InvestigationSummaryData,
    analysis: &InvestigationAnalysis,
) -> String {
    if let Some(summary) = data
        .account_analysis
        .as_ref()
        .and_then(|account| account.findings_summary.as_ref())
    {
        return findings_summary_text(
            summary.total_findings,
            summary.severity_breakdown.as_ref(),
            summary.top_finding_types.as_deref(),
        );
    }
    if let Some(summary) = data
        .organization_analysis
        .as_ref()
        .and_then(|organization| organization.findings_summary.as_ref())
    {
        return findings_summary_text(
            summary.total_findings,
            summary.severity_breakdown.as_ref(),
            summary.top_finding_types.as_deref(),
        );
    }
    // A finding-scoped pass reports no findings summary: its evidence is the finding
    // the scope names, so the count and the severity are read off that finding.
    let analysed = by_severity(&analysis.evidence);
    match analysed.first() {
        None => no_findings_text(),
        Some(worst) => format!(
            "The investigation analysed {analysed}, the worst of severity {severity} ({band}).",
            analysed = counted(analysed.len(), "finding", "findings"),
            severity = format_number(worst.severity),
            band = risk_level_of_severity(worst.severity),
        ),
    }
}

/// One `FindingsSummary` as text: the total, the severity breakdown and the top finding
/// types, each reported only when it has something to report.
fn findings_summary_text(
    total: Option<i32>,
    breakdown: Option<&crate::ops::types::SeverityBreakdown>,
    top_finding_types: Option<&[crate::ops::types::FindingTypeCount]>,
) -> String {
    let total = usize::try_from(total.unwrap_or_default()).unwrap_or_default();
    if total == 0 {
        return no_findings_text();
    }
    let mut text = format!(
        "The investigation analysed {}.",
        counted(total, "finding", "findings")
    );
    if let Some(bands) = breakdown.map(severity_breakdown_text) {
        if !bands.is_empty() {
            text.push_str(&format!(" By severity, {bands}."));
        }
    }
    let types = top_finding_types.unwrap_or_default();
    let named: Vec<String> = types
        .iter()
        .take(NAMED_FINDING_TYPES)
        .map(|entry| {
            format!(
                "{} ({})",
                entry.finding_type.as_deref().unwrap_or_default(),
                counted(
                    usize::try_from(entry.count.unwrap_or_default()).unwrap_or_default(),
                    "finding",
                    "findings"
                )
            )
        })
        .collect();
    if !named.is_empty() {
        text.push_str(&format!(
            " They came from {}{}.",
            listed(&named),
            further(types.len().saturating_sub(named.len()), "finding type")
        ));
    }
    text
}

/// A `SeverityBreakdown` as text: each band that holds analysed findings, worst band
/// first, in the order the `RiskLevel` scale grades them.
fn severity_breakdown_text(breakdown: &crate::ops::types::SeverityBreakdown) -> String {
    let bands = [
        (RISK_LEVEL_CRITICAL, breakdown.critical),
        (RISK_LEVEL_HIGH, breakdown.high),
        (RISK_LEVEL_MEDIUM, breakdown.medium),
        (RISK_LEVEL_LOW, breakdown.low),
        (RISK_LEVEL_INFO, breakdown.info),
    ];
    let counted_bands: Vec<String> = bands
        .iter()
        .filter_map(|(band, found)| {
            let found = usize::try_from(found.unwrap_or_default()).unwrap_or_default();
            (found > 0).then(|| format!("{found} {band}"))
        })
        .collect();
    listed(&counted_bands)
}

/// The resources the analysed findings implicate: the `AffectedResources` the account
/// analysis reports, and the pass's own key observations for a summary that carries no
/// account analysis.
fn affected_text(data: &crate::ops::types::InvestigationSummaryData) -> String {
    let resources = data
        .account_analysis
        .as_ref()
        .and_then(|account| account.affected_resources.as_deref())
        .unwrap_or_default();
    let named: Vec<String> = match resources.is_empty() {
        false => resources
            .iter()
            .take(NAMED_RESOURCES)
            .map(|resource| {
                let found =
                    usize::try_from(resource.finding_count.unwrap_or_default()).unwrap_or_default();
                format!(
                    "{} ({})",
                    resource
                        .identifier
                        .as_deref()
                        .or(resource.r#type.as_deref())
                        .unwrap_or_default(),
                    counted(found, "finding", "findings")
                )
            })
            .collect(),
        // The observations of the pass are its affected-resource list
        // ([`affected_resource_lines`]), which is what a finding-scoped summary
        // reports instead of an account-wide `AffectedResources` list.
        true => data
            .key_observations
            .as_ref()
            .and_then(|observed| observed.observations.as_deref())
            .unwrap_or_default()
            .iter()
            .take(NAMED_RESOURCES)
            .cloned()
            .collect(),
    };
    if named.is_empty() {
        return "No resource was implicated: the investigation analysed no findings, so there was \
                nothing for them to affect."
            .to_string();
    }
    format!(
        "The analysed findings affect {}{}.",
        listed(&named),
        further(
            resources.len().saturating_sub(named.len()),
            "affected resource"
        )
    )
}

/// The assessment the pass reached: its own conclusion about the activity
/// (`KeyObservations$Title` and `KeyObservations$Narrative`), the level it assessed and
/// how much of the evidence corroborates that level.
///
/// The structured summary of a pass that reached conclusions always carries both of those
/// members, so the fall back to the stored assessment is a guard against a structured
/// summary that one day reports neither, not a branch this service reaches today.
fn assessment_text(
    data: &crate::ops::types::InvestigationSummaryData,
    analysis: &InvestigationAnalysis,
) -> String {
    let observed = data.key_observations.as_ref();
    let title = observed
        .and_then(|observed| observed.title.as_deref())
        .unwrap_or(analysis.title.as_str());
    let narrative = observed
        .and_then(|observed| observed.narrative.as_deref())
        .unwrap_or(analysis.risk.as_str());
    format!(
        "GuardDuty assessed the activity as {level} risk with {confidence} confidence: {title}. \
         {narrative}",
        level = analysis.risk_level,
        confidence = analysis.confidence,
    )
}

/// What the pass recommends be done about the activity: the `Recommendations` an
/// account-wide or organization-wide summary carries, or the `Countermeasures` a
/// finding-scoped one does — one catalogue, reported under the member the investigation's
/// own type names.
fn recommended_text(data: &crate::ops::types::InvestigationSummaryData) -> String {
    let recommendations = data.recommendations.as_deref().unwrap_or_default();
    if !recommendations.is_empty() {
        let stated: Vec<String> = recommendations
            .iter()
            .take(STATED_ACTIONS)
            .map(|recommendation| {
                action_text(
                    recommendation.title.as_deref(),
                    recommendation.rationale.as_deref(),
                    recommendation.priority.as_deref(),
                )
            })
            .collect();
        return format!(
            "GuardDuty recommends the following. {}{}",
            stated.join(" "),
            further_sentence(
                recommendations.len().saturating_sub(stated.len()),
                "recommended action"
            )
        );
    }
    let countermeasures = data.countermeasures.as_deref().unwrap_or_default();
    if countermeasures.is_empty() {
        return "GuardDuty recommends no action for this investigation.".to_string();
    }
    let mut text = String::from("GuardDuty recommends the following countermeasures.");
    for countermeasure in countermeasures.iter().take(STATED_ACTIONS) {
        text.push_str(&format!(
            " Under the {tactic} defensive tactic:",
            tactic = countermeasure.defense_tactic.as_deref().unwrap_or_default(),
        ));
        for action in countermeasure
            .actions
            .as_deref()
            .unwrap_or_default()
            .iter()
            .take(STATED_ACTIONS)
        {
            text.push(' ');
            text.push_str(&action_text(
                action.title.as_deref(),
                action.description.as_deref(),
                action.priority.as_deref(),
            ));
        }
    }
    text
}

/// One recommended action as text: what to do, why the assessment calls for it, and how
/// soon (`ActionPriority`).
fn action_text(title: Option<&str>, rationale: Option<&str>, priority: Option<&str>) -> String {
    let mut text = title.unwrap_or_default().to_string();
    if let Some(rationale) = rationale {
        text.push(' ');
        text.push_str(rationale);
    }
    if let Some(priority) = priority {
        text.push_str(&format!(" The priority of this action is {priority}."));
    }
    text
}

/// The sentence a summary reports for a pass that read no findings at all: what it
/// looked for and that there was none of it, rather than an invented narrative.
fn no_findings_text() -> String {
    "The investigation analysed no findings: GuardDuty had produced none for the subject over the \
     window the pass queried."
        .to_string()
}

/// `values` as one English list — "a", "a and b", "a, b and c" — so a part of the
/// summary that reports several values reads as a sentence rather than as a list a
/// reader has to parse.
fn listed(values: &[String]) -> String {
    match values.split_last() {
        None => String::new(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

/// How the text counts the values it did not name one by one, as a clause it appends to
/// the list it did name; empty when everything was named.
fn further(rest: usize, noun: &str) -> String {
    match rest {
        0 => String::new(),
        rest => format!(
            ", and {}",
            counted(rest, &format!("further {noun}"), &format!("further {noun}s"))
        ),
    }
}

/// [`further`] as its own sentence, for a part whose items are sentences themselves.
fn further_sentence(rest: usize, noun: &str) -> String {
    match rest {
        0 => String::new(),
        rest => format!(
            " It recommends {}.",
            counted(rest, &format!("further {noun}"), &format!("further {noun}s"))
        ),
    }
}

/// How many accounts an organization-wide summary reports the organization held when the
/// pass ran (`OrganizationFindingsSummary$TotalAccountCount`), or none for a summary that
/// carries no organization analysis.
fn organization_accounts(data: &crate::ops::types::InvestigationSummaryData) -> usize {
    data.organization_analysis
        .as_ref()
        .and_then(|organization| organization.findings_summary.as_ref())
        .and_then(|summary| summary.total_account_count)
        .and_then(|accounts| usize::try_from(accounts).ok())
        .unwrap_or_default()
}
