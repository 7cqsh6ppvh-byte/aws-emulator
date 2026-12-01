// SPDX-License-Identifier: CC0-1.0

//! The `Test` side of this service's store.
//!
//! A test exists only WITHIN a service — `CreateTest` "creates a test for a service by
//! configuring a test template" and every operation that reaches one names the service's
//! ARN — so the records live inside the parent service's record
//! ([`super::ServiceRecord::tests`]), the way its assertions and service functions do:
//! removing the service removes its tests with it, and no lookup can reach a test whose
//! service is gone.
//!
//! Every `Test` body this crate returns is projected from a record here through
//! [`TestRecord::to_test`], so the writer and the readers cannot drift from one another or
//! from what was stored.
//!
//! Two readings an operation that configures a test has to make before it writes live here
//! as well, so every one of them makes them the same way:
//!
//! * [`catalog_template`] resolves the `testTemplateArn` a request configures against the
//!   service-owned catalog ([`super::TEST_TEMPLATE_CATALOG`]), because a template is not a
//!   caller's resource and an ARN of the modelled form says nothing about whether the
//!   service publishes the template it names.
//! * [`stop_condition_rejection`] refuses a stop-condition list that contradicts itself.
//!
//! What the resolved TEMPLATE then requires of the request's parameter values and of the
//! service's own state lives in [`super::test_templates`], beside the catalog that declares
//! it.
//!
//! The monitoring sources a test carries live in [`super::test_sources`], inside the test's
//! own record ([`TestRecord::sources`]) for the same reason a test lives inside its service's.

use std::collections::BTreeMap;
use std::time::SystemTime;

use std::collections::HashMap;

use crate::ops::types::{
    LoggingConfiguration, ResourceNotFoundException, StopCondition, Test, TestSummary,
    ValidationException,
};

use super::{
    arn_resource_id, to_date_time, ServiceRecord, TestSourceRecord, TestTemplateCatalogEntry,
    TEST_TEMPLATE_CATALOG, TEST_TEMPLATE_RESOURCE,
};

/// `resourceType` for a test — the `Test` shape's own name, which is what the type member
/// of a refusal reports. The prose a refusal's MESSAGE names the resource with is the same
/// word here, so one constant serves both.
pub const TEST_RESOURCE_TYPE: &str = "Test";

/// `resourceType` for a test template, as [`TEST_RESOURCE_TYPE`] is for a test: the
/// `TestTemplate` shape's own name.
pub const TEST_TEMPLATE_RESOURCE_TYPE: &str = "TestTemplate";

/// One test created on a service, and the sole source of every `Test` body this crate
/// returns.
///
/// What the caller CONFIGURED is kept exactly as the request stated it (the logging
/// destinations, the stop conditions, the parameter values), because those members are the
/// test's configuration and a reader has to see the configuration it asked for. Everything
/// else is derived: the id is minted, the name is the configured template's, the execution
/// role is resolved when the request names none ([`super::resolved_test_role_name`]), and the
/// two run counters start at zero because nothing has run the test yet.
#[derive(Debug, Clone)]
pub struct TestRecord {
    /// The minted `testId`; also this record's key in [`super::ServiceRecord::tests`].
    pub test_id: String,
    /// The ARN of the test template this test was created from, as the request configured
    /// it.
    pub test_template_arn: String,
    /// `Test$name` — "the name of the test". A `CreateTest` request states no name of its
    /// own and two tests of one service are told apart by their ids, so a created test is
    /// named after the id it was minted with (see [`test_name`]).
    pub name: String,
    pub logging_configuration: Option<LoggingConfiguration>,
    pub stop_conditions: Option<Vec<StopCondition>>,
    /// `Test$roleName` — the IAM execution role the test runs with: the role the request
    /// named, or the configured template's default when it named none (see
    /// [`super::resolved_test_role_name`]). Resolved once, at the write, so every read of
    /// the test reports the role the run will assume.
    pub role_name: Option<String>,
    /// The configured parameter values. Held ordered so a read answers the same way every
    /// time, whatever order the map arrived in.
    pub parameters: Option<BTreeMap<String, Vec<String>>>,
    /// How many runs of this test there have been, and how many of them succeeded — both
    /// `@required` on `Test`. A freshly created test has had none of either; the operations
    /// that run a test are what move them.
    pub total_test_runs: i32,
    /// See [`Self::total_test_runs`].
    pub successful_test_runs: i32,
    pub created_at: SystemTime,
    /// Creation order, from the store's monotonic counter — the order a listing scans in,
    /// and the position a page token names.
    pub sequence: u64,
    /// The monitoring sources configured on this test, keyed by the ARN of the alarm each
    /// one names. See [`super::test_sources`] — held inside the test's own record, so
    /// deleting the test (or the service that holds it) takes its sources with it, and
    /// BOUNDED at [`super::MAX_TEST_SOURCES_PER_TEST`] entries, the most a reader of them
    /// could report.
    pub sources: BTreeMap<String, TestSourceRecord>,
}

impl TestRecord {
    /// This record as the `Test` shape `CreateTest` and `GetTest` return.
    ///
    /// `serviceArn` is the ARN of the service this test is stored under — the test is
    /// nested in that service's record, so it is passed in rather than duplicated in every
    /// record.
    ///
    /// `actions` ("the fault actions the test runs") are the actions of the TEMPLATE the test
    /// was created from, so they are resolved from that template's catalog row rather than
    /// copied into every record: one declaration, which the template's own read reports too.
    pub fn to_test(&self, service_arn: &str) -> Test {
        Test {
            test_id: self.test_id.clone(),
            test_template_arn: self.test_template_arn.clone(),
            service_arn: service_arn.to_string(),
            name: self.name.clone(),
            actions: catalog_template(&self.test_template_arn)
                .map(super::template_actions),
            logging_configuration: self.logging_configuration.clone(),
            stop_conditions: self.stop_conditions.clone(),
            role_name: self.role_name.clone(),
            parameters: self
                .parameters
                .as_ref()
                .map(|values| values.clone().into_iter().collect()),
            total_test_runs: self.total_test_runs,
            successful_test_runs: self.successful_test_runs,
            creation_time: to_date_time(self.created_at),
        }
    }

    /// This record as the `TestSummary` shape `ListTests` enumerates — the same stored
    /// values the full `Test` projection reads, narrowed to the summary's members.
    pub fn to_summary(&self, service_arn: &str) -> TestSummary {
        TestSummary {
            test_id: self.test_id.clone(),
            test_template_arn: self.test_template_arn.clone(),
            service_arn: service_arn.to_string(),
            total_test_runs: self.total_test_runs,
            successful_test_runs: self.successful_test_runs,
            creation_time: to_date_time(self.created_at),
        }
    }

    /// Apply an `UpdateTest` to this record.
    ///
    /// Every member of that request beside the pair that ADDRESSES the test is optional, and
    /// each is applied exactly when it is present: a stated `parameters` map REPLACES the
    /// stored one wholesale (a key the request leaves out is a key the caller no longer wants
    /// the test configured with), and an absent one leaves the stored map where it is, so an
    /// update that states only an execution role changes only that role. `testId`,
    /// `testTemplateArn`, `name`, `creationTime` and the two run counters say which test this
    /// is and what has happened to it, so no update moves them.
    pub fn apply_update(
        &mut self,
        logging_configuration: Option<LoggingConfiguration>,
        stop_conditions: Option<Vec<StopCondition>>,
        role_name: Option<String>,
        parameters: Option<HashMap<String, Vec<String>>>,
    ) {
        if let Some(logging_configuration) = logging_configuration {
            self.logging_configuration = Some(logging_configuration);
        }
        if let Some(stop_conditions) = stop_conditions {
            self.stop_conditions = Some(stop_conditions);
        }
        if let Some(role_name) = role_name {
            self.role_name = Some(role_name);
        }
        if let Some(parameters) = parameters {
            self.parameters = Some(parameters.into_iter().collect());
        }
    }
}

impl ServiceRecord {
    /// The test this service holds for the template whose catalog id is `template_id`, if
    /// any.
    ///
    /// "Each service has one test per template" (the modelled `CreateTest` documentation),
    /// so this is what a create consults before storing a second test for a template the
    /// service already has one for. Matched on the template's CATALOG id rather than on the
    /// ARN as a whole, for the reason [`catalog_template`] resolves one that way.
    pub fn test_for_template(&self, template_id: &str) -> Option<&TestRecord> {
        self.tests
            .values()
            .find(|test| template_id_of(&test.test_template_arn) == template_id)
    }

    /// This service's tests in creation order — what `ListTests` enumerates before it
    /// projects them, and the order its `nextToken` names a position in.
    pub fn tests_in_creation_order(&self) -> Vec<&TestRecord> {
        let mut tests: Vec<&TestRecord> = self.tests.values().collect();
        tests.sort_by_key(|test| test.sequence);
        tests
    }
}

/// The catalog entry the `testTemplateArn` `arn` names, or `None` when this service
/// publishes no template under it.
///
/// Resolved on the template's catalog id — the part of the ARN's resource segment after
/// `test-template/` — because that id is which template the value names, while the
/// partition, Region and account segments say where it is addressed from: the catalog is
/// SERVICE-owned and the same template is published in every Region, so a request is not
/// configuring a different template by addressing it in another one.
pub fn catalog_template(arn: &str) -> Option<&'static TestTemplateCatalogEntry> {
    let template_id = template_id_of(arn);
    TEST_TEMPLATE_CATALOG
        .iter()
        .find(|entry| entry.resource_id == template_id)
}

/// The catalog id a test-template ARN carries: its resource segment with the
/// `test-template/` qualifier removed, which is how [`super::test_template_arn`] mints one.
///
/// A value whose resource segment carries no such qualifier has no id to take, so it is its
/// own: the caller sent it, and nothing of it can be dropped without inventing one.
pub(super) fn template_id_of(arn: &str) -> &str {
    let resource_id = arn_resource_id(arn);
    resource_id
        .strip_prefix(TEST_TEMPLATE_RESOURCE)
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(resource_id)
}

/// The refusal MESSAGE for a `testId` that names no stored test of the addressed service.
///
/// Fixed text for this error class: a test is addressed by the PAIR (`testId`, `serviceArn`)
/// — the id identifies the test within its service — so the refusal states that pair's rule
/// rather than echoing either value, and the same sentence answers an id that never named a
/// test and one whose test has since been deleted.
pub const TEST_NOT_FOUND_MESSAGE: &str =
    "No test was found for the provided test ID and service ARN. Verify that the test ID and \
     service ARN belong to the same service, then try again.";

/// The `StopConditionSource` value that names NO source — the modelled enum's `none`, beside
/// `aws:cloudwatch:alarm`.
pub const STOP_CONDITION_SOURCE_NONE: &str = "none";

/// The refusal for a `testId` that names no stored test of its service.
///
/// A test is identified by that id within its service rather than by an ARN of its own, so
/// the id is the `resourceId` the refusal reports — the same shape the refusal for an
/// assertion or a service function takes — while the message states the pair's rule
/// ([`TEST_NOT_FOUND_MESSAGE`]).
pub fn test_not_found(test_id: &str) -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: TEST_NOT_FOUND_MESSAGE.to_string(),
        resource_id: Some(test_id.to_string()),
        resource_type: Some(TEST_RESOURCE_TYPE.to_string()),
    }
}

/// The refusal for a `testTemplateArn` that names no template this service publishes, as the
/// operations that CONFIGURE a test from one answer it.
///
/// The sentence is fixed for this error class (see
/// [`super::TEST_TEMPLATE_DOES_NOT_EXIST_MESSAGE`]); the `resourceId` is the template's
/// catalog id, the identifier the catalog itself holds for the template, rather than the
/// whole ARN whose partition, Region and account segments say where the template would be
/// addressed rather than which template it is — the same reading every other refusal in this
/// crate takes of an ARN.
pub fn test_template_not_found(arn: &str) -> ResourceNotFoundException {
    let template_id = template_id_of(arn);
    ResourceNotFoundException {
        message: super::TEST_TEMPLATE_DOES_NOT_EXIST_MESSAGE.to_string(),
        resource_id: Some(template_id.to_string()),
        resource_type: Some(TEST_TEMPLATE_RESOURCE_TYPE.to_string()),
    }
}

/// The name a created test carries: `Test-<testId>`.
///
/// `Test$name` is `@required` and a `CreateTest` request carries no name member, so the
/// service names the test itself, after the id it was just minted with — which is what tells
/// two tests of one service apart.
pub fn test_name(test_id: &str) -> String {
    format!("Test-{test_id}")
}

/// The refusal MESSAGE for a stop condition whose `source` is `none` and whose `value` is
/// not empty. The source the request named is its one variable part.
pub fn stop_condition_value_not_allowed_message(source: &str) -> String {
    format!("Stop condition with source '{source}' must not have a value.")
}

/// The refusal a `stopConditions` list that contradicts itself is answered with, or `None`
/// when every condition in it is one a test run could act on.
///
/// A stop condition is "a CloudWatch alarm that automatically stops a test run if it breaches
/// its threshold" and both its members are `@required`, so `value` is the alarm the source
/// names: a condition whose source is `none` names no source at all and so has no value to
/// carry, and one that carries a value anyway states two different things. It is refused
/// rather than stored, so a configuration this service accepts is one a test run could
/// honour.
pub fn stop_condition_rejection(
    stop_conditions: Option<&Vec<StopCondition>>,
) -> Option<ValidationException> {
    let offending = stop_conditions?.iter().find(|condition| {
        condition.source == STOP_CONDITION_SOURCE_NONE && !condition.value.is_empty()
    })?;
    Some(ValidationException {
        message: stop_condition_value_not_allowed_message(&offending.source),
        reason: Some("INVALID_FIELD_VALUE".to_string()),
        field_list: None,
    })
}

/// Mint a fresh `testId`.
///
/// `TestId` is constrained `len 1..`, which a UUID from this crate's one minting path
/// satisfies; none of its bits comes from the request, so two tests configured from the
/// same template in different services never collide.
pub fn mint_test_id(region: &str) -> String {
    super::mint_uuid(region)
}
