// SPDX-License-Identifier: CC0-1.0

//! What a function's TENANT ISOLATION configuration requires of an invocation of it, and
//! which features it rules out for the function itself.
//!
//! `TenancyConfig` is "the tenant isolation mode configuration for a Lambda function. This
//! allows you to configure specific tenant isolation strategies for your function
//! invocations", and the mode it carries is REQUIRED of it
//! (`smithy_query(query="shape",shape="TenancyConfig")`:
//! `TenantIsolationMode` is `@required`, "Tenant isolation mode allows for invocation to be
//! sent to a corresponding execution environment dedicated to a specific tenant ID") — so a
//! function configured this way has no un-tenanted execution environment to be invoked in:
//! every invocation of it belongs to one tenant, named by `TenantId`, "the identifier of the
//! tenant in a multi-tenant Lambda function".
//!
//! That is why an invocation of such a function that names no tenant is REFUSED rather than
//! served: there is no environment it could be sent to, and running it in one built for no
//! tenant is exactly what the configuration exists to prevent — an environment is keyed by
//! the tenant it serves ([`super::execution::warm_pool`]), so nothing a handler left behind
//! for one tenant is reachable from another's invocation.
//!
//! # How it is stated
//!
//! The requirement is CONDITIONAL on the stored configuration of the function the call
//! addressed, so no constraint of an input shape can express it and no envelope of the
//! request walk states it: Lambda words this refusal itself, and the sentence it words it in
//! is part of the error's contract. So the sentence here is LAMBDA's own text for this error
//! class, as its documentation of invoking a tenant-isolated function words it — not a
//! sentence composed by analogy with how another conditionally required member of this
//! service is refused ("Runtime is required if the deployment package is a .zip file
//! archive", which is the model's own wording of THAT requirement, quoted in
//! [`crate::ops::create_function`]).
//!
//! It travels as the modelled `InvalidParameterValueException` (400, "One of the parameters
//! in the request is not valid"), which is the error AWS answers this refusal with: RECORDED,
//! from the corpus unit
//! `lambda.invoke-without-tenant-id-on-tenant-isolated-function-rejected`, whose check names
//! that code for an invoke of a tenant-isolated function carrying no tenant.
//!
//! The requirement is the FUNCTION's rather than one operation's, so it is read in one place
//! and applied by every invoking operation that can name a tenant, before anything runs,
//! before any environment is chosen and before the invocation is metered.
//!
//! The requirement runs in BOTH directions, because an environment is dedicated to the
//! tenant it serves: an invocation that ENTERS one has to name the tenant it is for when the
//! function is isolated, and an invocation that names a tenant of a function that is NOT
//! isolated names a tenant no environment of it is keyed by, so it is refused rather than
//! served in the one un-tenanted environment such a function has
//! ([`tenancy_invocation_refusal`]). A call that enters no execution environment at all — the
//! dry run, which "validate[s] parameter values and verif[ies] that the user or role has
//! permission to invoke the function" and runs nothing — needs no environment to be chosen
//! for it, so it needs no tenant either; it is still held to the surplus-tenant half, which
//! is a statement about the value the request carried.
//!
//! A function carrying no `TenancyConfig` at all asks for no tenant, and is invoked exactly
//! as before by a call that names none.
//!
//! # What a tenant-isolated function may not also have
//!
//! The configuration "cannot be modified after function creation" (`TenancyConfig`'s own
//! documentation), and the isolation it promises is that every invocation is "sent to a
//! corresponding execution environment dedicated to a specific tenant ID". Three features of
//! a function contradict that, and AWS refuses each of them for such a function rather than
//! configuring it ([`tenant_isolated_feature_refusal`]):
//!
//! * a FUNCTION URL, which is an endpoint "you can use to invoke your function" carrying no
//!   tenant at all, so every request to it would have to enter an environment dedicated to
//!   none;
//! * PROVISIONED CONCURRENCY, which keeps initialised environments of one qualifier warm for
//!   whatever invocation arrives next — environments no tenant's invocation may be served in;
//! * SNAPSTART, which serves every invocation from one snapshot of an initialised
//!   environment, which is the opposite of an environment built per tenant.
//!
//! Each is a property of the FUNCTION rather than of one operation, so the question is asked
//! here and the operations that would configure one of them ask it — `CreateFunctionUrlConfig`,
//! `PutProvisionedConcurrencyConfig`, and `CreateFunction`/`UpdateFunctionConfiguration` for
//! the configuration that applies SnapStart.

use super::*;

/// Lambda's own sentence for an invocation of a tenant-isolated function that names no
/// tenant: that the function invoked is configured for tenancy, and what the caller has to
/// do about it.
///
/// Fixed text throughout, as Lambda words this error class (see the module header): it has no
/// variable part, because what makes the member required is the configuration being in force
/// at all rather than any value it or the request carries, so nothing of either is quoted
/// into it.
pub const ABSENT_TENANT_ID_MESSAGE: &str = "The invoked function is enabled with tenancy \
     configuration. Add a valid tenant ID in your request and try again.";

/// Lambda's sentence for an invocation that names a tenant of a function configured for no
/// tenancy: that the function invoked is not enabled for tenancy, and what the caller has to
/// do about it.
///
/// Fixed text throughout, worded as the sentence above is for the opposite direction of the
/// same requirement: nothing of the request or of the stored configuration is quoted into it,
/// because what makes the member unacceptable is the absence of the configuration rather than
/// any value either carries — and the tenant the caller named is its own value, never echoed
/// back.
pub const UNEXPECTED_TENANT_ID_MESSAGE: &str = "The invoked function is not enabled with \
     tenancy configuration. Remove the tenant ID from your request and try again.";

/// The refusal an invocation owes for the tenant it named — or did not — against the tenancy
/// configuration of the function it addressed, and `None` when the invocation may be served.
///
/// `tenancy_config` is the configuration the invocation RESOLVED — the version's own stored
/// one — and `tenant_id` what the call carried. `enters_an_execution_environment` says
/// whether this call runs the function in one at all: a call that runs nothing (the dry run)
/// needs no environment chosen for it, so it needs no tenant either.
///
/// Both directions of the one requirement are decided here: an isolated function has to be
/// invoked for a tenant, and a function that is not isolated has to be invoked for none.
#[must_use]
pub fn tenancy_invocation_refusal(
    tenancy_config: Option<&TenancyConfig>,
    tenant_id: Option<&str>,
    enters_an_execution_environment: bool,
) -> Option<String> {
    let named_tenant = tenant_id.is_some_and(|tenant| !tenant.is_empty());
    if !tenant_isolated(tenancy_config) {
        return named_tenant.then(|| UNEXPECTED_TENANT_ID_MESSAGE.to_string());
    }
    if named_tenant || !enters_an_execution_environment {
        return None;
    }
    Some(ABSENT_TENANT_ID_MESSAGE.to_string())
}

/// Whether `tenancy_config` — a function's stored `TenancyConfig` — dedicates each execution
/// environment of it to ONE tenant, which is what every rule in this module turns on.
///
/// A function carrying no configuration, or one carrying a mode that isolates nothing
/// ([`PER_TENANT_MODES`]), is not isolated.
#[must_use]
pub fn tenant_isolated(tenancy_config: Option<&TenancyConfig>) -> bool {
    tenancy_config
        .map(|config| config.tenant_isolation_mode.as_str())
        .is_some_and(isolates_per_tenant)
}

/// A FUNCTION URL, as the refusal below names the feature a tenant-isolated function may not
/// have: "a dedicated HTTP(S) endpoint for your Lambda function" (`FunctionUrlConfig`).
pub const FUNCTION_URL_FEATURE: &str = "Function URL";

/// PROVISIONED CONCURRENCY, as the refusal below names it: "the amount of provisioned
/// concurrency to allocate for the version or alias"
/// (`PutProvisionedConcurrencyConfig$ProvisionedConcurrentExecutions`).
pub const PROVISIONED_CONCURRENCY_FEATURE: &str = "Provisioned concurrency";

/// SNAPSTART, as the refusal below names it — the model's own name for the setting
/// (`FunctionConfiguration$SnapStart`).
pub const SNAP_START_FEATURE: &str = "SnapStart";

/// The refusal a request that would give the function `feature` owes when that function is
/// tenant-isolated, and `None` when it is not.
///
/// `feature` is the feature the request would configure, named as the model names it
/// ([`FUNCTION_URL_FEATURE`], [`PROVISIONED_CONCURRENCY_FEATURE`], [`SNAP_START_FEATURE`]):
/// it is the ONE variable part of the sentence, because what the caller has to change is
/// which of the two the function is to have, and the isolation itself cannot be changed after
/// the function is created.
#[must_use]
pub fn tenant_isolated_feature_refusal(
    tenancy_config: Option<&TenancyConfig>,
    feature: &str,
) -> Option<String> {
    tenant_isolated(tenancy_config).then(|| tenant_isolated_feature_message(feature))
}

/// The sentence [`tenant_isolated_feature_refusal`] answers.
///
/// Worded as AWS words a feature one configuration of a function rules out for it — the
/// feature, then the functions it is not supported for, which is how the recorded SnapStart
/// exclusion of this service reads ([`super::snap_start::snap_start_unsupported_message`]:
/// "<runtime> is not supported for SnapStart enabled functions.") — over the phrase AWS's own
/// recorded tenancy refusal names this configuration by ("The invoked function is enabled with
/// tenancy configuration", [`ABSENT_TENANT_ID_MESSAGE`]).
#[must_use]
pub fn tenant_isolated_feature_message(feature: &str) -> String {
    format!("{feature} is not supported for functions enabled with tenancy configuration.")
}

/// The `TenantIsolationMode` values that dedicate an execution environment to ONE tenant,
/// and so the ones whose invocations have to name the tenant they are for.
///
/// From the model's own enum (`smithy_query(query="shape",shape="TenantIsolationMode")`:
/// `PER_TENANT`), whose one value is such a mode — "Tenant isolation mode allows for
/// invocation to be sent to a corresponding execution environment dedicated to a specific
/// tenant ID". A mode this model GAINS is covered only once it is placed here, so a mode that
/// isolates nothing never silently starts requiring a tenant; the test below is what fails
/// when the model declares one this list does not classify.
const PER_TENANT_MODES: &[&str] = &["PER_TENANT"];

/// Whether `mode` is one of those modes ([`PER_TENANT_MODES`]).
#[must_use]
fn isolates_per_tenant(mode: &str) -> bool {
    PER_TENANT_MODES.contains(&mode)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One tenancy configuration, as a function configured for isolation holds one.
    fn isolated(mode: &str) -> TenancyConfig {
        TenancyConfig {
            tenant_isolation_mode: mode.to_string(),
        }
    }

    /// One row: the function's configuration, what the call named as its tenant, whether the
    /// call enters an execution environment, and whether it is refused.
    struct Row<'a> {
        case: &'a str,
        tenancy_config: Option<&'a TenancyConfig>,
        tenant_id: Option<&'a str>,
        enters: bool,
        refused: bool,
    }

    /// RULE: an invocation that enters an execution environment of a function configured for
    /// tenant isolation has to name the tenant it is for, and an invocation of a function
    /// configured for no tenancy may name none.
    ///
    /// The rows differ along what the rule generalises over: whether the function carries a
    /// configuration at all, which mode it carries, what the invocation named as its tenant,
    /// and whether the call enters an execution environment at all.
    #[test]
    fn an_invocation_of_an_isolated_function_has_to_name_its_tenant() {
        let per_tenant = isolated("PER_TENANT");
        let unknown_mode = isolated("NOT_A_MODE");
        let rows: Vec<Row<'_>> = vec![
            Row {
                case: "an isolated function, invoked with a tenant",
                tenancy_config: Some(&per_tenant),
                tenant_id: Some("tenant-a"),
                enters: true,
                refused: false,
            },
            Row {
                case: "an isolated function, invoked with a tenant of digits",
                tenancy_config: Some(&per_tenant),
                tenant_id: Some("00000000"),
                enters: true,
                refused: false,
            },
            Row {
                case: "an isolated function, invoked with no tenant at all",
                tenancy_config: Some(&per_tenant),
                tenant_id: None,
                enters: true,
                refused: true,
            },
            Row {
                case: "an isolated function, invoked with an empty tenant",
                tenancy_config: Some(&per_tenant),
                tenant_id: Some(""),
                enters: true,
                refused: true,
            },
            Row {
                case: "an isolated function, validated with no tenant and no environment \
                       entered",
                tenancy_config: Some(&per_tenant),
                tenant_id: None,
                enters: false,
                refused: false,
            },
            Row {
                case: "an isolated function, validated with a tenant and no environment \
                       entered",
                tenancy_config: Some(&per_tenant),
                tenant_id: Some("tenant-a"),
                enters: false,
                refused: false,
            },
            Row {
                case: "a function configured for no tenancy, invoked with no tenant",
                tenancy_config: None,
                tenant_id: None,
                enters: true,
                refused: false,
            },
            Row {
                case: "a function configured for no tenancy, invoked with a tenant",
                tenancy_config: None,
                tenant_id: Some("tenant-a"),
                enters: true,
                refused: true,
            },
            Row {
                case: "a function configured for no tenancy, validated with a tenant",
                tenancy_config: None,
                tenant_id: Some("tenant-a"),
                enters: false,
                refused: true,
            },
            Row {
                case: "a function configured for no tenancy, invoked with an empty tenant",
                tenancy_config: None,
                tenant_id: Some(""),
                enters: true,
                refused: false,
            },
            Row {
                case: "a mode this model does not declare, invoked with no tenant",
                tenancy_config: Some(&unknown_mode),
                tenant_id: None,
                enters: true,
                refused: false,
            },
            Row {
                case: "a mode this model does not declare, invoked with a tenant",
                tenancy_config: Some(&unknown_mode),
                tenant_id: Some("tenant-a"),
                enters: true,
                refused: true,
            },
        ];
        for row in rows {
            let case = row.case;
            let stated =
                tenancy_invocation_refusal(row.tenancy_config, row.tenant_id, row.enters);
            assert_eq!(
                stated.is_some(),
                row.refused,
                "case {case:?}: expected refused {}, got {stated:?}",
                row.refused
            );
        }
    }

    /// The sentence is Lambda's own text for this error class, carrying nothing of the
    /// request or of the stored configuration (see the module header) — one per direction of
    /// the requirement.
    #[test]
    fn the_refusal_is_worded_as_lambda_words_this_error_class() {
        let stated = tenancy_invocation_refusal(Some(&isolated("PER_TENANT")), None, true);
        assert_eq!(
            stated.as_deref(),
            Some(
                "The invoked function is enabled with tenancy configuration. Add a valid \
                 tenant ID in your request and try again."
            ),
            "expected Lambda's own sentence for this error class, got {stated:?}"
        );
        let surplus = tenancy_invocation_refusal(None, Some("tenant-a"), true);
        assert_eq!(
            surplus.as_deref(),
            Some(
                "The invoked function is not enabled with tenancy configuration. Remove the \
                 tenant ID from your request and try again."
            ),
            "expected Lambda's own sentence for a surplus tenant, got {surplus:?}"
        );
    }

    /// RULE: a tenant-isolated function may have none of the features that serve an
    /// invocation from an environment no tenant's invocation keyed, and a function that is
    /// not isolated may have every one of them.
    ///
    /// The rows span what the rule generalises over: each feature the rule names, against
    /// each kind of configuration a function carries.
    #[test]
    fn a_tenant_isolated_function_may_not_have_any_of_the_excluded_features() {
        let per_tenant = isolated("PER_TENANT");
        let features = [
            FUNCTION_URL_FEATURE,
            PROVISIONED_CONCURRENCY_FEATURE,
            SNAP_START_FEATURE,
        ];
        for feature in features {
            let refused = tenant_isolated_feature_refusal(Some(&per_tenant), feature);
            assert_eq!(
                refused.as_deref(),
                Some(
                    format!("{feature} is not supported for functions enabled with tenancy \
                             configuration.")
                        .as_str()
                ),
                "case {feature:?} on an isolated function: expected the exclusion, got \
                 {refused:?}"
            );
            for (case, config) in [
                ("a function configured for no tenancy", None),
                (
                    "a mode this model does not declare",
                    Some(isolated("NOT_A_MODE")),
                ),
            ] {
                let allowed = tenant_isolated_feature_refusal(config.as_ref(), feature);
                assert!(
                    allowed.is_none(),
                    "case {feature:?} on {case:?}: expected no refusal, got {allowed:?}"
                );
            }
        }
    }

    /// RULE: every `TenantIsolationMode` the model declares is CLASSIFIED here, so a mode
    /// this model gains is read deliberately rather than falling into one answer by default.
    ///
    /// The generated catalog of the member's values is the source
    /// (`crate::ops::types::TENANT_ISOLATION_MODE_VALUES`, which the model's
    /// `TenantIsolationMode` enum renders): a value it gains that dedicates an environment
    /// belongs in [`PER_TENANT_MODES`], and one that isolates nothing has to be placed
    /// outside it with the reason — either way this test is what asks for the decision.
    #[test]
    fn every_mode_the_model_declares_is_classified() {
        for mode in crate::ops::types::TENANT_ISOLATION_MODE_VALUES {
            assert!(
                PER_TENANT_MODES.contains(mode),
                "case {mode:?}: the model declares a tenant isolation mode this module does \
                 not classify; place it in PER_TENANT_MODES, or outside it with the reason \
                 it dedicates no environment"
            );
        }
    }
}
