// SPDX-License-Identifier: CC0-1.0

//! The monitoring sources attached to a test, and what the service requires of its invoker
//! role before it writes one.
//!
//! `PutTestSources` "adds or updates the monitoring sources on a test" and the operation is
//! transactional — "either every source is written or the call fails and nothing is written" —
//! so the records live inside the parent [`super::TestRecord`], keyed by the ALARM the source
//! names ([`TestRecord::sources`]): a put naming an alarm the test already carries updates
//! that source rather than adding a second one for the same alarm, and deleting the test (or
//! its service) takes its sources with it.
//!
//! Three readings live here, so every operation that reaches a test's sources makes them the
//! same way:
//!
//! * [`TestSourceRecord::to_summary`] projects the stored record into the `TestSourceSummary`
//!   union `ListTestSources` reports, deriving the alarm's name, Region and owning account
//!   from the alarm ARN itself rather than storing a second copy of them;
//! * [`source_type_of`] reads WHICH kind of source a `TestSourceInput` states, from the one
//!   member the union carries;
//! * [`success_criteria_permission_rejection`] is the permission rule: a success-criteria
//!   alarm decides whether a test run passes, so the service has to be able to READ that
//!   alarm under the role its `permissionModel` names, and a role that cannot is refused —
//!   before anything is written — naming the first permission it is missing.
//!
//! The permission verdict is taken on EVERY call and never cached on a record, for the reason
//! [`super::invoker_role`] takes its own on every call: the role's policies are edited outside
//! this service, so granting the permission flips an otherwise identical request from refused
//! to served with no further call here.

use std::collections::BTreeMap;
use std::time::SystemTime;

use ::service_common::iam_authorization as iam;

use crate::ops::types::{
    ObservabilityAlarmSummary, SuccessCriteriaAlarmSummary, TestSourceInput, TestSourceSummary,
    ValidationException,
};

use super::{to_date_time, TestRecord};

/// `TestSourceType` for a source that DECIDES whether a test run passes — the union's
/// `successCriteriaAlarm` member ("a success criteria alarm that determines whether the test
/// passes or fails"). One of the modelled enum's two values
/// (`smithy_query(query="shape", shape="TestSourceType")`).
pub const TEST_SOURCE_TYPE_SUCCESS_CRITERIA: &str = "SUCCESS_CRITERIA";

/// `TestSourceType` for a source included for VISIBILITY only — the union's
/// `observabilityAlarm` member ("an observability alarm included for visibility only"), the
/// other value of the modelled enum.
pub const TEST_SOURCE_TYPE_OBSERVABILITY: &str = "OBSERVABILITY";

/// The ceiling on how many monitoring sources one test holds.
///
/// MODELLED, not chosen: `ListTestSources` reports a test's sources as a
/// `TestSourceSummaryList`, constrained `@length ..25`, so a test carrying more than 25 of
/// them could not be read back at all. A put that would take a test past the ceiling is
/// refused with the quota error the operation models, and nothing is written.
pub const MAX_TEST_SOURCES_PER_TEST: usize = 25;

/// The resource type an ARN naming a CloudWatch alarm addresses: the token the alarm's ARN
/// carries before its name (`^arn:aws[a-zA-Z-]*:cloudwatch:…:alarm:.+$`, the modelled
/// `CloudWatchAlarmArn` pattern).
const ALARM_RESOURCE_TYPE: &str = "alarm";

/// The CloudWatch actions the service performs on a success-criteria alarm, in the order it
/// needs them: it reads the alarm's configuration and state, then the record of when that
/// state changed, which is what deciding a test run against the alarm takes.
///
/// A role missing more than one of them is refused on the FIRST it is missing, so a caller
/// granting what each refusal names reaches the next one.
pub const SUCCESS_CRITERIA_ALARM_ACTIONS: [&str; 2] = [
    "cloudwatch:DescribeAlarms",
    "cloudwatch:DescribeAlarmHistory",
];

/// `ValidationException$reason` for a refusal that is not about the SHAPE of a value the
/// request sent: every value of the request is well formed and names what the caller meant,
/// and what the service cannot do is act on it — one of the modelled
/// `ValidationExceptionReason` values, beside the three that name a field fault.
const VALIDATION_REASON_OTHER: &str = "OTHER";

/// One monitoring source configured on a test, and the sole source of every
/// `TestSourceSummary` this crate returns.
#[derive(Debug, Clone)]
pub struct TestSourceRecord {
    /// Which kind of source this is — one of [`TEST_SOURCE_TYPE_SUCCESS_CRITERIA`] and
    /// [`TEST_SOURCE_TYPE_OBSERVABILITY`], read from the member the request's union carried
    /// ([`source_type_of`]), so the type and the member a summary reports it back under can
    /// never disagree.
    pub source_type: String,
    /// The ARN of the CloudWatch alarm this source names; also this record's key in
    /// [`TestRecord::sources`].
    pub alarm_arn: String,
    /// `createdAt` — "the timestamp when the source was configured", which is the instant of
    /// the put that configured it: a put that UPDATES a source configures it anew.
    pub created_at: SystemTime,
    /// Creation order within the test — the order a listing scans in and the position a page
    /// token names. Kept across an update, so re-configuring a source does not move it past
    /// sources added after it.
    pub sequence: u64,
}

impl TestSourceRecord {
    /// This record as the `TestSourceSummary` union `ListTestSources` reports.
    ///
    /// The summary's `alarmName`, `region` and `accountId` are all `@required` and all three
    /// are fields of the alarm ARN this record holds (`arn:<partition>:cloudwatch:<region>:
    /// <account>:alarm:<name>`), so they are DERIVED from it through the tree's one reading
    /// of an ARN rather than stored a second time: a source cannot report an account or a
    /// Region other than the one its alarm is addressed in. A value carrying no such field —
    /// one the modelled `CloudWatchAlarmArn` pattern would not admit — reports the empty
    /// string for it rather than a value nothing in the request said.
    pub fn to_summary(&self) -> TestSourceSummary {
        let parsed = ::service_common::arn::parse(&self.alarm_arn);
        let alarm_name =
            ::service_common::arn::resource_id_of_type(&self.alarm_arn, ALARM_RESOURCE_TYPE)
                .unwrap_or_default()
                .to_string();
        let region = parsed.map(|arn| arn.region).unwrap_or_default().to_string();
        let account_id = parsed.map(|arn| arn.account).unwrap_or_default().to_string();
        if self.source_type == TEST_SOURCE_TYPE_OBSERVABILITY {
            return TestSourceSummary::observabilityAlarm(ObservabilityAlarmSummary {
                alarm_arn: self.alarm_arn.clone(),
                alarm_name,
                region,
                account_id,
                created_at: Some(to_date_time(self.created_at)),
            });
        }
        TestSourceSummary::successCriteriaAlarm(SuccessCriteriaAlarmSummary {
            alarm_arn: self.alarm_arn.clone(),
            alarm_name,
            region,
            account_id,
            created_at: Some(to_date_time(self.created_at)),
        })
    }
}

impl TestRecord {
    /// This test's monitoring sources in creation order — what `ListTestSources` enumerates
    /// before it projects them, and the order its `nextToken` names a position in.
    pub fn sources_in_creation_order(&self) -> Vec<&TestSourceRecord> {
        let mut sources: Vec<&TestSourceRecord> = self.sources.values().collect();
        sources.sort_by_key(|source| source.sequence);
        sources
    }
}

/// Which kind of source a `TestSourceInput` states, and the alarm it names.
///
/// The union carries "exactly one member", and that member is what decides both — so the
/// type is read from the member rather than from anything else in the request, the same way
/// an input source's type is read from its `ResourceConfiguration`.
pub fn source_type_of(source: &TestSourceInput) -> (&'static str, &str) {
    match source {
        TestSourceInput::successCriteriaAlarm(alarm) => {
            (TEST_SOURCE_TYPE_SUCCESS_CRITERIA, alarm.alarm_arn.as_str())
        }
        TestSourceInput::observabilityAlarm(alarm) => {
            (TEST_SOURCE_TYPE_OBSERVABILITY, alarm.alarm_arn.as_str())
        }
    }
}

/// Apply one put's sources to `sources`, as the transaction that writes them.
///
/// Keyed by the alarm each source names, so a source for an alarm the test already carries is
/// UPDATED — its type and its configuration instant are the ones this call states, while the
/// position it was first added at stays where it is — and one for an alarm it does not carry
/// is added at the next of the creation-order positions starting at `first_sequence`. A
/// request naming one alarm twice states its last entry for it, exactly as two successive puts
/// would.
///
/// The caller reserves those positions from the store's own counter (as many as
/// [`sources_after_put`] says are new), so the sources of a test are ordered within the same
/// sequence every paginated listing of this crate scans by.
pub fn apply_sources(
    sources: &mut BTreeMap<String, TestSourceRecord>,
    requested: &[TestSourceInput],
    now: SystemTime,
    first_sequence: u64,
) {
    let mut next_sequence = first_sequence;
    for source in requested {
        let (source_type, alarm_arn) = source_type_of(source);
        let sequence = match sources.get(alarm_arn) {
            Some(held) => held.sequence,
            None => {
                let sequence = next_sequence;
                next_sequence += 1;
                sequence
            }
        };
        sources.insert(
            alarm_arn.to_string(),
            TestSourceRecord {
                source_type: source_type.to_string(),
                alarm_arn: alarm_arn.to_string(),
                created_at: now,
                sequence,
            },
        );
    }
}

/// Remove one delete's sources from `sources`, as the transaction that writes them.
///
/// `DeleteTestSources` "removes monitoring sources from a test" and is "transactional and
/// idempotent — removing a source that is not attached is a no-op", so a request states WHICH
/// sources to drop and nothing about the rest: every other source keeps its record, its
/// configuration instant and its creation-order position, and a source the test does not carry
/// takes nothing with it.
///
/// A source is addressed by the ALARM it names, the same key [`apply_sources`] writes under: a
/// test carries at most one source per alarm, whichever type that source is, so the alarm names
/// the source to remove and a request restating one alarm twice removes the one source it has.
pub fn remove_sources(
    sources: &mut BTreeMap<String, TestSourceRecord>,
    requested: &[TestSourceInput],
) {
    for source in requested {
        let (_, alarm_arn) = source_type_of(source);
        sources.remove(alarm_arn);
    }
}

/// How many sources a test would hold once `requested` is applied to `sources` — the count
/// the per-test ceiling is held against, which counts a source that UPDATES one the test
/// already carries as the one source it is.
pub fn sources_after_put(
    sources: &BTreeMap<String, TestSourceRecord>,
    requested: &[TestSourceInput],
) -> usize {
    let mut keys: Vec<&str> = sources.keys().map(String::as_str).collect();
    for source in requested {
        let (_, alarm_arn) = source_type_of(source);
        if !keys.contains(&alarm_arn) {
            keys.push(alarm_arn);
        }
    }
    keys.len()
}

/// The sentence a put refused for a permission the service's invoker role does not carry is
/// worded with.
///
/// Fixed text for this error class around ONE variable part, the action: the permission that
/// is missing, named once as what the role lacks and once as what to grant it.
pub fn missing_permission_message(action: &str) -> String {
    format!(
        "The service IAM role is missing the {action} permission, required for success-criteria \
         evaluation. Add {action} to that role, then retry."
    )
}

/// The refusal a put of a SUCCESS-CRITERIA source is answered with when the service's invoker
/// role cannot read the alarm it names, or `None` when nothing of the kind is shown.
///
/// A success-criteria alarm is what decides whether a test run passed, so the service has to
/// read that alarm under the role `PermissionModel$invokerRoleName` names
/// ([`super::invoker_role`]): a role whose policies could not allow one of
/// [`SUCCESS_CRITERIA_ALARM_ACTIONS`] is a source no run could ever evaluate, so the put is
/// refused — naming the FIRST action the role is missing — and nothing is written.
///
/// What the role may do is read through the IAM service's OWN accessor for the policies in
/// force on an identity, in the SAME shared engine this store lives in, so a policy
/// `iam:PutRolePolicy` wrote takes effect on the next put and deleting it lifts the grant
/// again. The question asked of those documents is the tree's weaker one
/// ([`::service_common::iam_authorization::identity_may_allow_action`]): a grant scoped to
/// resources this service may not even be about, and one whose condition that evaluator
/// cannot decide, both count as carrying the permission, so a put is refused only where no
/// readable document could allow the action at all.
///
/// Two cases are left unjudged, for the reason [`super::invoker_role`] leaves them so — in
/// neither is there anything the account's records say about the role: an engine carrying no
/// IAM store, and a name those records hold no role under.
///
/// The IAM guard is taken and released inside this call, so no caller holds the IAM store and
/// this service's own store at once.
pub fn success_criteria_permission_rejection<Eng: Send + Sync + 'static>(
    engine: &Eng,
    invoker_role_name: &str,
) -> Option<ValidationException> {
    let missing = missing_success_criteria_action(engine, invoker_role_name)?;
    Some(ValidationException {
        message: missing_permission_message(missing),
        reason: Some(VALIDATION_REASON_OTHER.to_string()),
        // The refusal is about what the ROLE carries rather than about a member of this
        // request, so there is no field to name: `fieldList` entries carry a per-field
        // sentence, and no member of the request is at fault.
        field_list: None,
    })
}

/// The first action of [`SUCCESS_CRITERIA_ALARM_ACTIONS`] the invoker role does not carry, or
/// `None` when it carries them all — and for the two unjudged cases
/// [`success_criteria_permission_rejection`] names.
fn missing_success_criteria_action<Eng: Send + Sync + 'static>(
    engine: &Eng,
    invoker_role_name: &str,
) -> Option<&'static str> {
    let iam = super::invoker_role::iam_state(engine)?;
    let held = iam.lock();
    let key = ::service_com_amazonaws_iam_awsidentitymanagementv20100508::state::name_key(
        super::invoker_role::role_name(invoker_role_name),
    );
    let role_arn = held.roles.get(&key)?.arn.clone();
    let documents = iam::prepare_documents(
        &held
            .principal_policies(&role_arn)
            .unwrap_or_default()
            .documents,
    );
    SUCCESS_CRITERIA_ALARM_ACTIONS
        .iter()
        .copied()
        .find(|action| !iam::identity_may_allow_action(&documents, action))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a summary's `alarmName`, `region` and `accountId` are the fields of the alarm ARN
    /// the source names, whatever Region, account and alarm name that ARN carries.
    #[test]
    fn a_summary_reports_the_fields_of_the_alarm_arn() {
        let rows = [
            (
                "a plain alarm name",
                "arn:aws:cloudwatch:us-west-2:000000000000:alarm:CheckoutLatency",
                "CheckoutLatency",
                "us-west-2",
                "000000000000",
            ),
            (
                "another Region and account",
                "arn:aws:cloudwatch:eu-central-1:123456789012:alarm:orders-5xx",
                "orders-5xx",
                "eu-central-1",
                "123456789012",
            ),
            (
                "a name carrying a colon",
                "arn:aws-us-gov:cloudwatch:us-gov-west-1:210987654321:alarm:tier:1:p99",
                "tier:1:p99",
                "us-gov-west-1",
                "210987654321",
            ),
        ];
        for (case, alarm_arn, name, region, account) in rows {
            let record = TestSourceRecord {
                source_type: TEST_SOURCE_TYPE_SUCCESS_CRITERIA.to_string(),
                alarm_arn: alarm_arn.to_string(),
                created_at: SystemTime::UNIX_EPOCH,
                sequence: 1,
            };
            let TestSourceSummary::successCriteriaAlarm(summary) = record.to_summary() else {
                panic!("case {case:?}: a success-criteria source reports that member");
            };
            assert_eq!(
                (
                    summary.alarm_name.as_str(),
                    summary.region.as_str(),
                    summary.account_id.as_str()
                ),
                (name, region, account),
                "case {case:?}: unexpected derived fields for {alarm_arn:?}"
            );
        }
    }

    /// RULE: the refusal names the missing action twice — as what the role lacks and as what
    /// to grant — around fixed text, whichever action it is.
    #[test]
    fn the_refusal_names_the_action_that_is_missing() {
        for action in SUCCESS_CRITERIA_ALARM_ACTIONS {
            let message = missing_permission_message(action);
            assert_eq!(
                message,
                format!(
                    "The service IAM role is missing the {action} permission, required for \
                     success-criteria evaluation. Add {action} to that role, then retry."
                ),
                "case {action:?}: unexpected wording {message:?}"
            );
        }
    }
}
