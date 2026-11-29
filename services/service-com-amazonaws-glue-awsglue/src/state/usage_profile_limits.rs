// SPDX-License-Identifier: CC0-1.0

//! The usage profile the CALLER of a request is bound to, and the parameter ranges that
//! profile holds a job run to.
//!
//! A usage profile is an admin's statement of what the identities bound to it may ask a job
//! for: "Specifies the values that an admin sets for each job or session parameter configured
//! in a Glue usage profile" (`ConfigurationObject`), each parameter carrying a `DefaultValue`
//! together with the `MinValue`/`MaxValue` it may take. An identity is bound to one by a TAG
//! on the calling identity ([`USAGE_PROFILE_TAG_KEY`]), so which profile is in force is a fact
//! about the REQUEST's credential rather than about the job it names — which is why it is
//! resolved here, once, rather than per operation.
//!
//! Two pieces, each held in exactly one place:
//!
//! 1. **which profile** — the tag the calling identity carries
//!    ([`caller_usage_profile`]): the session tags the mint of this credential attached, and
//!    the tags the IAM entity the credential speaks for holds, read through that service's own
//!    accessor (`resource_tags`), so a tag `iam:TagRole` wrote takes effect on the next
//!    request and untagging lifts it again. WHO the credential speaks for comes from STS's own
//!    resolution of the access key id — the same record `sts:GetCallerIdentity` answers from,
//!    which is also what an assumed-role call made by another service (a Step Functions task
//!    running as a state machine's execution role, say) is resolved as.
//! 2. **what it bounds** — the `ConfigurationObject` the profile configures for the parameter
//!    ([`job_run_profile_refusal`]): a request whose value for a bounded parameter falls
//!    outside that parameter's range is refused with the operation's own
//!    `InvalidInputException` BEFORE anything is written, so no run the profile forbids is
//!    recorded.
//!
//! ## The callers no profile bounds
//!
//! * a credential whose identity carries no [`USAGE_PROFILE_TAG_KEY`] tag — the unbound
//!   position every identity is in until an admin tags it;
//! * a tag naming a profile this account does not hold: the bounds it would be held to are not
//!   a fact this emulator has, and refusing on a profile nothing states would refuse calls AWS
//!   serves;
//! * an engine carrying no STS or IAM store, where no session and no tagged identity can
//!   exist, and an expired session credential, which speaks for nobody;
//! * a parameter the profile's configuration does not bound, and a bound that is no number at
//!   all: `ConfigValueString` is free text, so a bound may equally be a count, a fraction or a
//!   NAME (`G.1X`), and only the numbers are ordered
//!   ([`numeric_configuration_value`], the one reading of such a value in this crate).

use std::collections::HashMap;
use std::time::SystemTime;

use ::service_com_amazonaws_iam_awsidentitymanagementv20100508::state as iam_store;
use ::service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts_store;

use super::security_configurations::numeric_configuration_value;
use super::*;

/// The tag key an identity is bound to a Glue usage profile by, as Glue documents it for
/// usage profiles: the tag's VALUE is the name of the profile the identity's calls are held
/// to.
pub const USAGE_PROFILE_TAG_KEY: &str = "glue:UsageProfile";

/// The job parameters a usage profile's `JobConfiguration` can bound, named as a profile keys
/// them — the member of a job definition each one configures, in the lowerCamel spelling the
/// parameters of a profile are keyed by (`workerType`, `numberOfWorkers`; see
/// [`super::configuration_object_defect`]) — paired with the value ONE `StartJobRun` request
/// carries for it.
///
/// Only the parameters whose values are QUANTITIES are listed: a range is an ordering, so a
/// parameter whose values are names (a worker type, a boolean) carries no range to compare and
/// what it admits is its `AllowedValues` list instead. A parameter the request does not carry a
/// value for states nothing for this request to bound, so it is left out.
fn job_run_parameters(input: &StartJobRunInput) -> Vec<(&'static str, f64)> {
    [
        // "The JobRun timeout in minutes" (`StartJobRun$Timeout`).
        ("timeout", input.timeout.map(f64::from)),
        // "The number of workers of a defined workerType that are allocated when a job runs"
        // (`StartJobRun$NumberOfWorkers`).
        (
            "numberOfWorkers",
            input.number_of_workers.map(f64::from),
        ),
        // "The number of Glue data processing units (DPUs) that can be allocated when this job
        // runs" (`StartJobRun$MaxCapacity`).
        ("maxCapacity", input.max_capacity),
    ]
    .into_iter()
    .filter_map(|(parameter, value)| value.map(|value| (parameter, value)))
    .collect()
}

/// Why the usage profile the caller of this `StartJobRun` is bound to refuses the run it asks
/// for, as the `Message` of the refusal — and `None` when nothing bounds it (see the module
/// docs).
///
/// Call it BEFORE the run is recorded: a run the profile forbids is one AWS never creates.
///
/// Resolving the caller goes through STS's own resolution, which first materialises the session
/// expiries the clock has already made due; that write is owed at the same instant whether or
/// not anybody called.
pub fn job_run_profile_refusal<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
    input: &StartJobRunInput,
) -> Option<String> {
    let parameters = job_run_parameters(input);
    if parameters.is_empty() {
        return None;
    }
    let profile = caller_usage_profile(engine, ctx)?;
    let state = service_state(engine)?;
    // The profile is COPIED out from under the store's guard, which is given up with this
    // block: the refusal is then composed without holding it, and the operation takes it
    // afterwards for the write.
    let configuration = {
        let store = state.lock();
        store
            .usage_profiles
            .get(&profile)?
            .configuration
            .job_configuration
            .clone()?
    };
    configured_range_refusal(&profile, &configuration, &parameters)
}

/// The first parameter of `parameters` whose value falls outside the range `configuration`
/// configures for it, as the sentence the refusal carries.
///
/// The walk is in the order [`job_run_parameters`] states the parameters in, so a request
/// breaking the bounds of more than one is always refused for the same one. Each side of a
/// range is read only where the profile states it: a parameter the profile bounds on one side
/// alone is bounded on that side and unbounded on the other.
fn configured_range_refusal(
    profile: &str,
    configuration: &HashMap<String, ConfigurationObject>,
    parameters: &[(&str, f64)],
) -> Option<String> {
    for (parameter, value) in parameters {
        let Some(object) = configuration.get(*parameter) else {
            continue;
        };
        let minimum = object
            .min_value
            .as_deref()
            .and_then(numeric_configuration_value);
        let maximum = object
            .max_value
            .as_deref()
            .and_then(numeric_configuration_value);
        let outside = minimum.is_some_and(|minimum| *value < minimum)
            || maximum.is_some_and(|maximum| *value > maximum);
        if outside {
            // The bounds are quoted as the profile's own TEXT rather than as the numbers they
            // parsed to, so the sentence states the range an admin configured.
            return Some(messages::value_outside_profile_range(
                parameter,
                object.min_value.as_deref().unwrap_or_default(),
                object.max_value.as_deref().unwrap_or_default(),
                profile,
            ));
        }
    }
    None
}

/// The name of the usage profile this request's caller is bound to, or `None` for every caller
/// no profile bounds (see the module docs).
///
/// The tag is looked for first among the SESSION tags the mint of this credential attached and
/// then among the tags the IAM entity it speaks for holds, because a session tag is the more
/// specific of the two — the same precedence IAM itself reads a principal's tags in.
pub fn caller_usage_profile<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &::smithy_server_runtime::OperationContext<'_>,
) -> Option<String> {
    let access_key_id = ::engine::extract_akid(&ctx.parts().headers);
    let iam = iam_store::service_state(engine);
    // A LONG-TERM access key speaks for the IAM user that holds it; a key IAM holds no record
    // of is this emulator's own published credential, which no IAM record tags.
    let long_term = {
        let held = iam.as_ref().map(|state| state.lock());
        sts_store::long_term_identity(held.as_deref(), &access_key_id)
    };
    // The identity the credential speaks for, the role of an assumed-role session, and the
    // session tags the mint attached.
    let resolved = match sts_store::service_state(engine) {
        Some(sts) => sts_store::resolve_request_caller(
            &mut sts.lock(),
            &access_key_id,
            SystemTime::now(),
            ctx.credential_store(),
            long_term.clone(),
        )
        // An expired session credential speaks for nobody, so no profile is in force on it.
        .ok()
        .map(|caller| (caller.identity.arn, caller.role_arn, caller.tags))?,
        // No STS store on this engine: the only identity a request can present is the
        // long-term one resolved above, and it belongs to no session.
        None => (long_term.arn.clone(), None, Vec::new()),
    };
    let (identity_arn, session_role_arn, session_tags) = resolved;
    if let Some(bound) = tagged_profile(
        session_tags
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str())),
    ) {
        return Some(bound);
    }
    let iam = iam?;
    let store = iam.lock();
    // The tags in force on an assumed-role session are the ROLE's, addressed by the ARN the
    // account holds the role under — which carries its PATH, where the session ARN does not.
    let entity_arn = match ::service_common::iam_role::assumed_role_session_role_name(
        &identity_arn,
    ) {
        Some(role_name) => session_role_arn.or_else(|| {
            store
                .roles
                .get(&iam_store::name_key(role_name))
                .map(|role| role.arn.clone())
        })?,
        None => identity_arn,
    };
    let held = store.resource_tags(&entity_arn)?;
    tagged_profile(
        held.iter()
            .map(|tag| (tag.key.as_str(), tag.value.as_str())),
    )
}

/// The profile `tags` bind their holder to: the value held under [`USAGE_PROFILE_TAG_KEY`],
/// and `None` when they carry no such tag or carry it empty.
///
/// A tag key is compared case-INSENSITIVELY, because IAM tag keys "are not case sensitive, but
/// case is preserved" (`Tag$Key`), so an identity tagged in another casing is bound to the same
/// profile.
fn tagged_profile<'a, I: IntoIterator<Item = (&'a str, &'a str)>>(tags: I) -> Option<String> {
    tags.into_iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(USAGE_PROFILE_TAG_KEY))
        .map(|(_, value)| value.to_string())
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One parameter's configuration, as a profile's `JobConfiguration` holds it.
    fn bounded(minimum: Option<&str>, maximum: Option<&str>) -> ConfigurationObject {
        ConfigurationObject {
            default_value: None,
            allowed_values: None,
            min_value: minimum.map(ToString::to_string),
            max_value: maximum.map(ToString::to_string),
        }
    }

    /// A `JobConfiguration` holding one parameter's configuration.
    fn configuration(parameter: &str, object: ConfigurationObject) -> HashMap<String, ConfigurationObject> {
        HashMap::from([(parameter.to_string(), object)])
    }

    /// One row of the range table: the case, the parameter the profile configures, the two
    /// bounds it configures for it, the value a run asks for, and whether that value is refused.
    type RangeRow = (
        &'static str,
        &'static str,
        Option<&'static str>,
        Option<&'static str>,
        f64,
        bool,
    );

    /// One row of the binding table: the case, the tags an identity holds, and the profile they
    /// bind it to.
    type BindingRow = (
        &'static str,
        &'static [(&'static str, &'static str)],
        Option<&'static str>,
    );

    /// RULE: a value inside the range the profile configures is admitted and one outside it is
    /// refused, whichever parameter the profile bounds and whichever side the value breaks —
    /// and the sentence carries the range the profile states and the profile's own name.
    #[test]
    fn a_value_outside_the_configured_range_is_refused() {
        let profile = "capped";
        let rows: &[RangeRow] = &[
            ("at the maximum", "timeout", Some("1"), Some("10"), 10.0, false),
            ("one above the maximum", "timeout", Some("1"), Some("10"), 11.0, true),
            ("at the minimum", "timeout", Some("2"), Some("10"), 2.0, false),
            ("one below the minimum", "timeout", Some("2"), Some("10"), 1.0, true),
            ("inside the range", "timeout", Some("1"), Some("10"), 5.0, false),
            ("a maximum alone, above it", "numberOfWorkers", None, Some("4"), 5.0, true),
            ("a maximum alone, under it", "numberOfWorkers", None, Some("4"), 4.0, false),
            ("a minimum alone, below it", "numberOfWorkers", Some("2"), None, 1.0, true),
            ("a minimum alone, above it", "numberOfWorkers", Some("2"), None, 64.0, false),
            ("a fractional maximum, above it", "maxCapacity", None, Some("0.0625"), 1.0, true),
            ("a fractional maximum, at it", "maxCapacity", None, Some("0.0625"), 0.0625, false),
            // `ConfigValueString` is free text, so a bound that is a NAME orders nothing.
            ("a bound that is no number", "numberOfWorkers", None, Some("G.1X"), 99.0, false),
            ("no bound at all", "timeout", None, None, 9_999.0, false),
        ];
        for (case, parameter, minimum, maximum, value, refused) in rows {
            let held = configuration(parameter, bounded(*minimum, *maximum));
            let stated =
                configured_range_refusal(profile, &held, &[(parameter, *value)]);
            assert_eq!(
                stated.is_some(),
                *refused,
                "case {case:?}: expected refused={refused}, got {stated:?}"
            );
            if let Some(stated) = stated {
                let expected = format!(
                    "Provided {parameter} is not within the range [{},{}] in {profile} profile.",
                    minimum.unwrap_or_default(),
                    maximum.unwrap_or_default()
                );
                assert_eq!(
                    stated, expected,
                    "case {case:?}: expected {expected:?}, got {stated:?}"
                );
            }
        }
    }

    /// RULE: a parameter the profile does not configure at all is bounded by nothing, whatever
    /// it carries — the bounds are per parameter, not per request.
    #[test]
    fn a_parameter_the_profile_does_not_configure_is_unbounded() {
        let held = configuration("timeout", bounded(Some("1"), Some("10")));
        let stated = configured_range_refusal("capped", &held, &[("numberOfWorkers", 500.0)]);
        assert!(
            stated.is_none(),
            "case \"an unconfigured parameter\": expected no refusal, got {stated:?}"
        );
    }

    /// RULE: the request's values are read off the members `StartJobRun` carries them in, and a
    /// member the request leaves out states nothing to bound.
    #[test]
    fn the_parameters_read_are_the_ones_the_request_carries() {
        let bare = StartJobRunInput {
            job_name: "nightly".to_string(),
            ..StartJobRunInput::default()
        };
        assert!(
            job_run_parameters(&bare).is_empty(),
            "case \"a start carrying no bounded member\": expected no parameter, got {:?}",
            job_run_parameters(&bare)
        );
        let full = StartJobRunInput {
            job_name: "nightly".to_string(),
            timeout: Some(11),
            number_of_workers: Some(2),
            max_capacity: Some(0.0625),
            ..StartJobRunInput::default()
        };
        let read = job_run_parameters(&full);
        assert_eq!(
            read,
            vec![
                ("timeout", 11.0),
                ("numberOfWorkers", 2.0),
                ("maxCapacity", 0.0625)
            ],
            "case \"a start carrying every bounded member\": got {read:?}"
        );
    }

    /// RULE: the profile in force is the one the identity's `glue:UsageProfile` tag names,
    /// whatever the tag key's casing, and an identity carrying no such tag — or carrying it
    /// empty — is bound to none.
    #[test]
    fn the_binding_tag_names_the_profile_in_force() {
        let rows: &[BindingRow] = &[
            ("no tag at all", &[], None),
            ("the binding tag", &[("glue:UsageProfile", "capped")], Some("capped")),
            (
                "the binding tag in another casing",
                &[("Glue:usageprofile", "capped")],
                Some("capped"),
            ),
            (
                "another tag beside it",
                &[("team", "etl"), ("glue:UsageProfile", "capped")],
                Some("capped"),
            ),
            ("the binding tag held empty", &[("glue:UsageProfile", "")], None),
            ("a tag that is not the binding one", &[("glue:Usage", "capped")], None),
        ];
        for (case, tags, expected) in rows {
            let bound = tagged_profile(tags.iter().copied());
            assert_eq!(
                bound.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {bound:?}"
            );
        }
    }
}
