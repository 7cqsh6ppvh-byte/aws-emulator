// SPDX-License-Identifier: CC0-1.0

//! End-to-end cover for CloudWatchOmni's service level objectives (SLOs).
//!
//! Every call goes through a real operation handler holding the SAME shared engine the
//! router hands every service, so a create is observable by the reader that runs next.
//! Failures are the operations' own modelled errors, so each assertion checks the wire
//! facts that are requirements: the HTTP status and the error code.
//!
//! The suite asserts the RULES rather than one recorded exchange:
//!
//! * `CreateOmniSlo` mints the SLO in an EXISTING space and `GetOmniSlo`, `ListOmniSlos`
//!   and `UpdateOmniSlo` answer from that same store;
//! * every derived member (`sloId`, `sloArn`, `accountId`, `revision`, `updatedAt`) is
//!   computed from the request and the store rather than fixed, and a name is not an
//!   SLO's identity, so two SLOs of one space may share one;
//! * `OmniSlo.state` is absent on create and computed on read: the store holds no
//!   telemetry for an SLI's query to read, so the SLO cannot be measured and reports
//!   NODATA;
//! * the definition rules the model documents — which SLI halves combine, the target's
//!   published bounds, the published window lengths — are enforced on the create AND on
//!   the update, and nothing is persisted for a refused request;
//! * an update applies each supplied member, leaves every omitted one alone, and moves
//!   `revision` exactly when the SLI is replaced;
//! * a listing reports the space's SLOs in the order and page size asked for, narrowed
//!   by the filters the model declares, and its `nextToken` resumes the same sequence;
//! * a delete is idempotent and refuses an SLO that alerts reference unless `force`;
//! * an alert built on an SLO needs that SLO in its own space.
//!
//! Each assertion names its case and the actual value, so a failure identifies the row
//! of the table that broke.

use std::sync::Arc;

use smithy_server_runtime::{
    EmbeddedEmulator, MultiServiceRouter, Operation, OperationContext, OperationError, Service,
};

use service_com_amazonaws_cloudwatchomni_cloudwatchomnifrontend as omni;

use omni::ops::create_access_grant::CreateAccessGrant;
use omni::ops::create_access_profile::CreateAccessProfile;
use omni::ops::create_alert::{CreateAlert, CreateAlertError};
use omni::ops::create_domain::CreateDomain;
use omni::ops::create_omni_slo::{CreateOmniSlo, CreateOmniSloError};
use omni::ops::create_space::CreateSpace;
use omni::ops::delete_omni_slo::{DeleteOmniSlo, DeleteOmniSloError};
use omni::ops::get_alert::GetAlert;
use omni::ops::get_omni_slo::{GetOmniSlo, GetOmniSloError};
use omni::ops::list_omni_slos::{ListOmniSlos, ListOmniSlosError};
use omni::ops::update_omni_slo::{UpdateOmniSlo, UpdateOmniSloError};
use omni::ops::types::{
    AccessGrantPrincipal, AlertEvaluation, AlertRuleQuery, CreateAccessGrantInput,
    CreateAccessProfileInput, CreateAlertInput, CreateDomainInput, CreateOmniSloInput,
    CreateOmniSloOutput, CreateSpaceInput, DeleteOmniSloInput, DeleteOmniSloOutput, GetAlertInput,
    GetOmniSloInput, GetOmniSloOutput, ListOmniSlosInput, ListOmniSlosOutput, OmniSlo,
    ResourceScope, Rule, ScopedActions, Sli, SliEvents, SliPeriodCondition, SliPeriods, SloAlertCondition,
    SloCalendarWindow, SloErrorBudgetCondition, SloObjective, SloRollingWindow, SloRule,
    SloServiceAttributes, SloTimeWindow, UpdateOmniSloInput, UpdateOmniSloOutput,
};
use omni::state::{
    slo_in_use_message, slo_not_found_message, ACCESS_PROFILE_RESOURCE_TYPE,
    ASSUME_ACCESS_PROFILE_ACTION, CONFLICT_TYPE_RESOURCE_IN_USE,
    SLO_ROLLING_WINDOW_DAYS as MODELLED_ROLLING_WINDOW_DAYS, SLO_STATE_NODATA,
};

/// The region the suite signs for; the handlers record the signed region on each
/// resource, so every ARN below is expected to carry it.
const REGION: &str = "us-west-2";

/// The Region a second space is created in — an account holds at most one space per
/// Region, so a case needing two spaces signs the second create for another Region.
const OTHER_REGION: &str = "eu-central-1";

/// The access key id the suite signs with.
const ACCESS_KEY_ID: &str = "AKIDEMULATOR";

/// A role ARN satisfying `Arn`'s `^arn:.+$`, which `CreateSpace` requires.
const DATA_ACCESS_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/OmniData";

/// A well-formed `SpaceId` (its modelled pattern) that names nothing.
const MISSING_SPACE_ID: &str = "00000000-0000-4000-8000-000000000000";

/// A well-formed `SloId` (its modelled `^[0-9a-f]{32}$`) that names nothing.
const MISSING_SLO_ID: &str = "0123456789abcdef0123456789abcdef";

/// Whether `value` satisfies `SloId`'s modelled `@length(32..32)` over `^[0-9a-f]{32}$`,
/// from `smithy_query(query="shape",shape="SloId")`.
fn is_slo_id(value: &str) -> bool {
    value.len() == 32
        && value
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

/// Whether `value` satisfies `Arn`'s modelled `^arn:.+$`.
fn is_arn(value: &str) -> bool {
    value
        .strip_prefix("arn:")
        .is_some_and(|rest| !rest.is_empty())
}

/// Whether `value` satisfies `AccountId`'s modelled `^[0-9]{12}$`.
fn is_account_id(value: &str) -> bool {
    value.len() == 12 && value.chars().all(|c| c.is_ascii_digit())
}

/// A SigV4 `Authorization` header whose credential scope names this service's signing
/// name (the router's routing key), `region` and `ACCESS_KEY_ID`.
fn signed_request_parts_in(region: &str) -> http::request::Parts {
    let (parts, ()) = http::Request::builder()
        .method("POST")
        .uri("/service/CloudWatchOmniFrontend/operation/Unused")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={ACCESS_KEY_ID}/20260101/{region}/cloudwatch/aws4_request, \
                 SignedHeaders=host, Signature=emulator"
            ),
        )
        .body(())
        .expect("a well-formed request")
        .into_parts();
    parts
}

/// One emulator: one shared engine, the service mounted on a router, and the request
/// metadata a handler reads.
struct Omni {
    engine: Arc<engine::InMemoryEngine>,
    service: omni::EmulatedService<engine::InMemoryEngine>,
    router: MultiServiceRouter,
    parts: http::request::Parts,
    other_parts: http::request::Parts,
}

impl Omni {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(omni::EmulatedService::new(Arc::clone(&engine)));
        Self {
            service: omni::EmulatedService::new(Arc::clone(&engine)),
            engine,
            router,
            parts: signed_request_parts_in(REGION),
            other_parts: signed_request_parts_in(OTHER_REGION),
        }
    }

    fn ctx(&self) -> OperationContext<'_> {
        OperationContext::new(
            &self.parts,
            self.service.definition().identity(),
            EmbeddedEmulator::from_router(self.router.clone()),
        )
    }

    /// The same, for a request signed for [`OTHER_REGION`].
    fn other_ctx(&self) -> OperationContext<'_> {
        OperationContext::new(
            &self.other_parts,
            self.service.definition().identity(),
            EmbeddedEmulator::from_router(self.router.clone()),
        )
    }

    /// The account's one domain.
    async fn domain(&self, case: &str) -> String {
        CreateDomain::new(Arc::clone(&self.engine))
            .handle(
                CreateDomainInput {
                    name: "omni-slo-lifecycle".to_string(),
                    identity_providers: vec!["IAM".to_string()],
                    client_token: Some("token-omni-slo-lifecycle".to_string()),
                    ..Default::default()
                },
                &self.ctx(),
            )
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: CreateDomain failed: {error:?}"))
            .domain
            .domain_id
    }

    /// A space of the account's domain, in the Region the suite signs for.
    async fn space(&self, case: &str) -> String {
        let domain_id = self.domain(case).await;
        CreateSpace::new(Arc::clone(&self.engine))
            .handle(
                CreateSpaceInput {
                    name: "omni-slo-space".to_string(),
                    domain_id,
                    data_access_role_arn: DATA_ACCESS_ROLE_ARN.to_string(),
                    ..Default::default()
                },
                &self.ctx(),
            )
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: CreateSpace failed: {error:?}"))
            .space
            .space_id
    }

    /// A second space, in another Region: an account holds at most one space per Region.
    async fn other_space(&self, case: &str, domain_id: &str) -> String {
        CreateSpace::new(Arc::clone(&self.engine))
            .handle(
                CreateSpaceInput {
                    name: "omni-slo-other-space".to_string(),
                    domain_id: domain_id.to_string(),
                    data_access_role_arn: DATA_ACCESS_ROLE_ARN.to_string(),
                    ..Default::default()
                },
                &self.other_ctx(),
            )
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: CreateSpace failed: {error:?}"))
            .space
            .space_id
    }

    async fn create_slo(
        &self,
        input: &CreateOmniSloInput,
    ) -> Result<CreateOmniSloOutput, CreateOmniSloError> {
        CreateOmniSlo::new(Arc::clone(&self.engine))
            .handle(input.clone(), &self.ctx())
            .await
    }

    async fn get_slo(
        &self,
        space_id: &str,
        slo_id: &str,
    ) -> Result<GetOmniSloOutput, GetOmniSloError> {
        GetOmniSlo::new(Arc::clone(&self.engine))
            .handle(
                GetOmniSloInput {
                    space_id: space_id.to_string(),
                    slo_id: slo_id.to_string(),
                },
                &self.ctx(),
            )
            .await
    }

    async fn update_slo(
        &self,
        input: &UpdateOmniSloInput,
    ) -> Result<UpdateOmniSloOutput, UpdateOmniSloError> {
        UpdateOmniSlo::new(Arc::clone(&self.engine))
            .handle(input.clone(), &self.ctx())
            .await
    }

    async fn list_slos(
        &self,
        input: &ListOmniSlosInput,
    ) -> Result<ListOmniSlosOutput, ListOmniSlosError> {
        ListOmniSlos::new(Arc::clone(&self.engine))
            .handle(input.clone(), &self.ctx())
            .await
    }

    async fn delete_slo(
        &self,
        input: &DeleteOmniSloInput,
    ) -> Result<DeleteOmniSloOutput, DeleteOmniSloError> {
        DeleteOmniSlo::new(Arc::clone(&self.engine))
            .handle(input.clone(), &self.ctx())
            .await
    }

    /// An access profile of `space_id` an alert may assume: the profile and the trust
    /// grant that records it, as `alert_lifecycle` does.
    async fn assumable_profile(&self, case: &str, domain_id: &str, space_id: &str) -> String {
        let profile = CreateAccessProfile::new(Arc::clone(&self.engine))
            .handle(
                CreateAccessProfileInput {
                    space_id: space_id.to_string(),
                    name: "omni-slo-profile".to_string(),
                    ..Default::default()
                },
                &self.ctx(),
            )
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: CreateAccessProfile failed: {error:?}"))
            .access_profile;
        CreateAccessGrant::new(Arc::clone(&self.engine))
            .handle(
                CreateAccessGrantInput {
                    domain_id: domain_id.to_string(),
                    space_id: space_id.to_string(),
                    name: "omni-slo-trust".to_string(),
                    permission: "CUSTOM".to_string(),
                    principal: AccessGrantPrincipal {
                        principal_type: "ALERT".to_string(),
                        principal_id: Some("omni-slo-alert".to_string()),
                        principal_attributes: None,
                    },
                    scoped_actions: Some(vec![ScopedActions {
                        actions: vec![ASSUME_ACCESS_PROFILE_ACTION.to_string()],
                        resources: Some(vec![ResourceScope {
                            resource_type: ACCESS_PROFILE_RESOURCE_TYPE.to_string(),
                            resource_arns: Some(vec![profile.arn.clone()]),
                            tags: None,
                            signal_types: None,
                            row_scope_groups: None,
                        }]),
                        context_conditions: None,
                    }]),
                    ..Default::default()
                },
                &self.ctx(),
            )
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: CreateAccessGrant failed: {error:?}"));
        profile.profile_id
    }

    /// An alert of `space_id` whose rule is built on `slo_id`, through the handler that
    /// owns it.
    async fn create_slo_alert(
        &self,
        space_id: &str,
        profile_id: &str,
        name: &str,
        slo_id: &str,
    ) -> Result<String, CreateAlertError> {
        let created = CreateAlert::new(Arc::clone(&self.engine))
            .handle(
                CreateAlertInput {
                    space_id: space_id.to_string(),
                    profile_id: profile_id.to_string(),
                    name: name.to_string(),
                    rule: Rule::sloRule(SloRule {
                        slo_id: Some(slo_id.to_string()),
                        condition: Some(SloAlertCondition::errorBudget(SloErrorBudgetCondition {
                            warning_threshold: Some(0.5),
                            critical_threshold: Some(1.0),
                        })),
                        evaluation: Some(AlertEvaluation {
                            interval_seconds: 300,
                            pending_duration_seconds: None,
                            recovery_duration_seconds: None,
                        }),
                        no_data: None,
                    }),
                    description: None,
                    notifications_enabled: None,
                    tags: None,
                    notification_rules: None,
                    client_token: None,
                },
                &self.ctx(),
            )
            .await?;
        Ok(created.alert.alert_id.unwrap_or_default())
    }
}

/// Require a modelled failure with the status and error code the model declares for it.
fn expect_modelled_error<O: std::fmt::Debug, E: OperationError + std::fmt::Debug>(
    case: &str,
    result: Result<O, E>,
    expected_status: u16,
    expected_code: &str,
) {
    match result {
        Ok(output) => panic!(
            "case {case:?}: expected {expected_code} ({expected_status}), got Ok({output:?})"
        ),
        Err(error) => {
            assert_eq!(
                error.shape_name(),
                expected_code,
                "case {case:?}: expected error code {expected_code}, got {error:?}"
            );
            assert_eq!(
                error.http_status(),
                expected_status,
                "case {case:?}: expected HTTP {expected_status} for {expected_code}, got {}",
                error.http_status()
            );
        }
    }
}

/// A query in a language `QueryLanguage` declares.
fn query(expression: &str) -> AlertRuleQuery {
    AlertRuleQuery {
        language: "SQL".to_string(),
        expression: expression.to_string(),
    }
}

/// A request-based SLI: the total, and exactly one of its two halves.
fn events_sli() -> Sli {
    Sli::Events(SliEvents {
        good: Some(query("SELECT count(*) FROM requests WHERE status < 500")),
        bad: None,
        total: query("SELECT count(*) FROM requests"),
    })
}

/// A time-slice SLI: one value per period, judged against a threshold.
fn periods_sli(period_minutes: Option<i32>) -> Sli {
    Sli::Periods(SliPeriods {
        period_minutes,
        query: query("SELECT avg(latency_ms) FROM requests"),
        good: None,
        bad: Some(SliPeriodCondition {
            comparator: "GT".to_string(),
            threshold: 250.0,
        }),
    })
}

/// An objective over a rolling window of `days`.
fn rolling_objective(target: f64, days: i32) -> SloObjective {
    SloObjective {
        target,
        warning_budget_consumed_ratio: Some(0.75),
        time_window: SloTimeWindow::Rolling(SloRollingWindow { days }),
    }
}

/// An objective over a calendar window of `unit`.
fn calendar_objective(target: f64, unit: &str) -> SloObjective {
    SloObjective {
        target,
        warning_budget_consumed_ratio: None,
        time_window: SloTimeWindow::Calendar(SloCalendarWindow {
            unit: unit.to_string(),
            week_start_day: None,
            time_zone: Some("Europe/London".to_string()),
        }),
    }
}

/// The service the SLOs below are about.
fn service_attributes() -> SloServiceAttributes {
    SloServiceAttributes {
        service_name: "checkout".to_string(),
        service_namespace: Some("retail".to_string()),
        cloud_provider: Some("aws".to_string()),
        cloud_account_id: None,
        cloud_region: Some(REGION.to_string()),
        deployment_environment_name: Some("prod".to_string()),
    }
}

/// A create naming `space_id`, `name` and the definition given.
fn create_input(space_id: &str, name: &str, sli: Sli, objective: SloObjective) -> CreateOmniSloInput {
    CreateOmniSloInput {
        space_id: space_id.to_string(),
        name: name.to_string(),
        description: Some("the checkout service's availability".to_string()),
        service_attributes: service_attributes(),
        sli,
        objective,
        tags: None,
        client_token: None,
    }
}

/// RULE: a created SLO is persisted and read back whole, with every derived member
/// computed from the request and the store, and its state reported only by the read.
#[tokio::test]
async fn a_created_slo_round_trips_through_get_and_reports_its_derived_members() {
    let omni = Omni::new();
    let space_id = omni.space("round trip").await;
    // Rows span the two `Sli` variants and the two `SloTimeWindow` variants the model
    // declares (`smithy_query(query="shape",shape="Sli,SloTimeWindow")`), the period
    // length left to its default beside one named, and two SLOs sharing a name — a name
    // is "Not unique within a space".
    for (case, name, sli, objective) in [
        (
            "an events SLI over a rolling window",
            "checkout-availability",
            events_sli(),
            rolling_objective(99.9, 28),
        ),
        (
            "a periods SLI over a calendar month",
            "checkout-latency",
            periods_sli(Some(5)),
            calendar_objective(99.0, "MONTH"),
        ),
        (
            "a periods SLI taking the default period length",
            "checkout-latency",
            periods_sli(None),
            calendar_objective(95.5, "WEEK"),
        ),
    ] {
        let input = create_input(&space_id, name, sli, objective);
        let created = omni
            .create_slo(&input)
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: CreateOmniSlo failed: {error:?}"))
            .slo;

        assert!(
            is_slo_id(&created.slo_id),
            "case {case:?}: expected a minted SloId, got {:?}",
            created.slo_id
        );
        assert!(
            is_arn(&created.slo_arn) && created.slo_arn.contains(REGION),
            "case {case:?}: expected an ARN in the signed Region, got {:?}",
            created.slo_arn
        );
        assert!(
            created.slo_arn.ends_with(&format!("slo/{}", created.slo_id)),
            "case {case:?}: expected the ARN to carry the SLO's own id, got {:?}",
            created.slo_arn
        );
        assert!(
            is_account_id(&created.account_id),
            "case {case:?}: expected an AccountId, got {:?}",
            created.account_id
        );
        assert_eq!(
            created.space_id, space_id,
            "case {case:?}: expected the space the create named, got {:?}",
            created.space_id
        );
        assert_eq!(
            created.revision, 1,
            "case {case:?}: expected a first revision, got {}",
            created.revision
        );
        assert!(
            created.state.is_none(),
            "case {case:?}: expected no state on the create, got {:?}",
            created.state
        );

        let read = omni
            .get_slo(&space_id, &created.slo_id)
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: GetOmniSlo failed: {error:?}"))
            .slo;
        assert_eq!(
            format!("{:?}", definition_of(&read)),
            format!("{:?}", definition_of(&created)),
            "case {case:?}: expected the read to report the created definition, got {:?}",
            definition_of(&read)
        );
        let state = read
            .state
            .as_ref()
            .unwrap_or_else(|| panic!("case {case:?}: expected a state on the read, got none"));
        assert_eq!(
            state.value, SLO_STATE_NODATA,
            "case {case:?}: expected an unmeasurable SLO to report {SLO_STATE_NODATA}, got {:?}",
            state.value
        );
        assert_eq!(
            state.transitioned_at,
            Some(read.updated_at),
            "case {case:?}: expected the transition at the record's updatedAt, got {:?}",
            state.transitioned_at
        );
    }
}

/// The members a read must report exactly as the create recorded them.
fn definition_of(slo: &OmniSlo) -> (String, Option<String>, String, String, i32, String) {
    (
        slo.slo_id.clone(),
        slo.description.clone(),
        slo.name.clone(),
        format!("{:?}", slo.sli),
        slo.revision,
        format!("{:?}", slo.objective),
    )
}

/// RULE: a definition outside what the model documents is refused with
/// `ValidationException` (400) and nothing is persisted — on the create and on the
/// update alike.
#[tokio::test]
async fn an_unmeasurable_definition_is_refused_and_nothing_is_persisted() {
    let omni = Omni::new();
    let space_id = omni.space("refused definitions").await;
    // Rows walk each documented rule: the events SLI's "exactly one of bad or good", the
    // periods SLI's own, the target's published bounds and decimal places, the
    // `warningBudgetConsumedRatio` range, a rolling window length between two admitted
    // ones, and a calendar unit the model does not enumerate.
    let rows: Vec<(&str, Sli, SloObjective)> = vec![
        (
            "an events SLI naming both halves",
            Sli::Events(SliEvents {
                good: Some(query("SELECT 1")),
                bad: Some(query("SELECT 2")),
                total: query("SELECT 3"),
            }),
            rolling_objective(99.9, 7),
        ),
        (
            "an events SLI naming neither half",
            Sli::Events(SliEvents {
                good: None,
                bad: None,
                total: query("SELECT 3"),
            }),
            rolling_objective(99.9, 7),
        ),
        (
            "a periods SLI naming both halves",
            Sli::Periods(SliPeriods {
                period_minutes: Some(1),
                query: query("SELECT 1"),
                good: Some(SliPeriodCondition {
                    comparator: "LT".to_string(),
                    threshold: 1.0,
                }),
                bad: Some(SliPeriodCondition {
                    comparator: "GT".to_string(),
                    threshold: 1.0,
                }),
            }),
            rolling_objective(99.9, 7),
        ),
        (
            "a period length the model does not publish",
            periods_sli(Some(2)),
            rolling_objective(99.9, 7),
        ),
        (
            "a query language the model does not declare",
            Sli::Events(SliEvents {
                good: None,
                bad: Some(AlertRuleQuery {
                    language: "SQL92".to_string(),
                    expression: "SELECT 1".to_string(),
                }),
                total: query("SELECT 2"),
            }),
            rolling_objective(99.9, 7),
        ),
        (
            "a target at its upper bound",
            events_sli(),
            rolling_objective(100.0, 7),
        ),
        (
            "a target at its lower bound",
            events_sli(),
            rolling_objective(0.0, 7),
        ),
        (
            "a target with four decimal places",
            events_sli(),
            rolling_objective(99.9999, 7),
        ),
        (
            "a warning ratio at its upper bound",
            events_sli(),
            SloObjective {
                target: 99.9,
                warning_budget_consumed_ratio: Some(1.0),
                time_window: SloTimeWindow::Rolling(SloRollingWindow { days: 7 }),
            },
        ),
        (
            "a rolling window between two published lengths",
            events_sli(),
            rolling_objective(99.9, 14),
        ),
        (
            "a calendar unit the model does not enumerate",
            events_sli(),
            calendar_objective(99.9, "QUARTER"),
        ),
    ];

    for (case, sli, objective) in rows {
        let refused = omni
            .create_slo(&create_input(&space_id, "refused-slo", sli.clone(), objective.clone()))
            .await;
        expect_modelled_error(case, refused, 400, "ValidationException");

        let patched = omni
            .update_slo(&UpdateOmniSloInput {
                space_id: space_id.clone(),
                slo_id: MISSING_SLO_ID.to_string(),
                sli: Some(sli),
                objective: Some(objective),
                ..Default::default()
            })
            .await;
        // The definition is judged before the SLO is looked up, so the refusal is about
        // the definition even for an id this space does not hold.
        expect_modelled_error(case, patched, 400, "ValidationException");
    }

    let listed = omni
        .list_slos(&ListOmniSlosInput {
            space_id: space_id.clone(),
            ..Default::default()
        })
        .await
        .expect("ListOmniSlos answers for a space the store holds")
        .items;
    assert!(
        listed.is_empty(),
        "case {:?}: expected a refused create to persist nothing, got {listed:?}",
        "nothing persisted"
    );
}

/// RULE: a published rolling window length is admitted, and the catalog is the model's.
#[tokio::test]
async fn every_published_rolling_window_length_is_admitted() {
    let omni = Omni::new();
    let space_id = omni.space("window catalog").await;
    // The catalog is the one the state module reads out of `SloRollingWindow.days`'s
    // model doc ("1, 7, 28 or 30"), walked whole rather than sampled, so an entry the
    // suite above does not cite is exercised too.
    for days in MODELLED_ROLLING_WINDOW_DAYS {
        let case = format!("a rolling window of {days} days");
        let created = omni
            .create_slo(&create_input(
                &space_id,
                "window-catalog",
                events_sli(),
                rolling_objective(99.9, *days),
            ))
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: CreateOmniSlo failed: {error:?}"));
        assert_eq!(
            format!("{:?}", created.slo.objective.time_window),
            format!("{:?}", SloTimeWindow::Rolling(SloRollingWindow { days: *days })),
            "case {case:?}: expected the window the create named, got {:?}",
            created.slo.objective.time_window
        );
    }
}

/// RULE: an SLO is addressed by its space AND its id, so neither an unknown id nor a
/// known id under another space resolves.
#[tokio::test]
async fn an_slo_is_addressed_by_its_space_and_its_id() {
    let omni = Omni::new();
    let domain_id = omni.domain("addressing").await;
    let space_id = omni.other_space("addressing", &domain_id).await;
    let held = omni
        .create_slo(&CreateOmniSloInput {
            space_id: space_id.clone(),
            ..create_input(&space_id, "addressed-slo", events_sli(), rolling_objective(99.0, 30))
        })
        .await
        .expect("CreateOmniSlo mints the SLO")
        .slo
        .slo_id;
    let other_space_id = omni.space("addressing").await;

    for (case, space, slo) in [
        ("an id the space does not hold", &space_id, MISSING_SLO_ID),
        ("a held id under another space", &other_space_id, held.as_str()),
        ("a space the account does not hold", &MISSING_SPACE_ID.to_string(), held.as_str()),
    ] {
        expect_modelled_error(
            case,
            omni.get_slo(space, slo).await,
            404,
            "ResourceNotFoundException",
        );
        expect_modelled_error(
            case,
            omni.update_slo(&UpdateOmniSloInput {
                space_id: space.clone(),
                slo_id: slo.to_string(),
                name: Some("renamed".to_string()),
                ..Default::default()
            })
            .await,
            404,
            "ResourceNotFoundException",
        );
    }

    // The miss is worded by the service's one SLO template, so a caller reads the same
    // sentence whichever operation reported it.
    match omni.get_slo(&space_id, MISSING_SLO_ID).await {
        Err(error) => {
            let rendered = format!("{error:?}");
            let expected = slo_not_found_message(MISSING_SLO_ID);
            assert!(
                rendered.contains(&expected),
                "case {:?}: expected the miss to carry {expected:?}, got {rendered}",
                "the miss wording"
            );
        }
        Ok(output) => panic!("expected a miss, got Ok({output:?})"),
    }

    // A space the store does not hold is a miss on the listing too, rather than an empty
    // page.
    expect_modelled_error(
        "a listing of a space the account does not hold",
        omni.list_slos(&ListOmniSlosInput {
            space_id: MISSING_SPACE_ID.to_string(),
            ..Default::default()
        })
        .await,
        404,
        "ResourceNotFoundException",
    );
}

/// RULE: a create replaying an idempotency token returns the SLO that token already
/// created, and a token presented against another space creates its own.
#[tokio::test]
async fn a_replayed_create_token_returns_the_original_slo() {
    let omni = Omni::new();
    let domain_id = omni.domain("idempotency").await;
    let space_id = omni.other_space("idempotency", &domain_id).await;
    let other_space_id = omni.space("idempotency").await;

    let mut input = create_input(&space_id, "token-slo", events_sli(), rolling_objective(99.9, 28));
    input.client_token = Some("create-slo-token".to_string());

    let first = omni
        .create_slo(&input)
        .await
        .expect("the first create mints an SLO")
        .slo;
    // A replay carrying other members is still the same token: the model declares no
    // error for one reused, and the original resource is what it is answered with.
    let mut replayed_input = input.clone();
    replayed_input.name = "another-name".to_string();
    replayed_input.objective = rolling_objective(95.0, 1);
    let replayed = omni
        .create_slo(&replayed_input)
        .await
        .expect("a replay is answered")
        .slo;
    assert_eq!(
        replayed.slo_id, first.slo_id,
        "case {:?}: expected the token's original SLO, got {:?}",
        "a replay in the same space", replayed.slo_id
    );
    assert_eq!(
        replayed.name, first.name,
        "case {:?}: expected the original members, got {:?}",
        "a replay in the same space", replayed.name
    );

    let elsewhere = omni
        .create_slo(&CreateOmniSloInput {
            space_id: other_space_id.clone(),
            ..input.clone()
        })
        .await
        .expect("the token names nothing in another space")
        .slo;
    assert_ne!(
        elsewhere.slo_id, first.slo_id,
        "case {:?}: expected a token of another space to mint its own SLO, got {:?}",
        "the same token in another space", elsewhere.slo_id
    );

    // A delete releases the token, so a later create under it mints a new SLO rather
    // than resurrecting the deleted one.
    omni.delete_slo(&DeleteOmniSloInput {
        space_id: space_id.clone(),
        slo_id: first.slo_id.clone(),
        force: None,
    })
    .await
    .expect("DeleteOmniSlo removes the SLO");
    let after_delete = omni
        .create_slo(&input)
        .await
        .expect("the create runs again")
        .slo;
    assert_ne!(
        after_delete.slo_id, first.slo_id,
        "case {:?}: expected a fresh SLO once the token's own was deleted, got {:?}",
        "a replay after the delete", after_delete.slo_id
    );
}

/// RULE: an update writes each member it supplies, leaves every omitted one alone, and
/// moves `revision` exactly when the SLI is replaced.
#[tokio::test]
async fn an_update_applies_each_supplied_member_and_moves_the_revision_only_for_the_sli() {
    let omni = Omni::new();
    let space_id = omni.space("update").await;
    let created = omni
        .create_slo(&create_input(
            &space_id,
            "updated-slo",
            events_sli(),
            rolling_objective(99.9, 28),
        ))
        .await
        .expect("CreateOmniSlo mints the SLO")
        .slo;

    // Rows span each member of the patch, alone, then one carrying several at once: the
    // members that are not supplied must come through untouched.
    for (case, patch, expected_revision_bump) in [
        (
            "a rename",
            UpdateOmniSloInput {
                name: Some("renamed-slo".to_string()),
                ..Default::default()
            },
            0,
        ),
        (
            "a new description",
            UpdateOmniSloInput {
                description: Some("a new description".to_string()),
                ..Default::default()
            },
            0,
        ),
        (
            "a new objective",
            UpdateOmniSloInput {
                objective: Some(calendar_objective(99.5, "WEEK")),
                ..Default::default()
            },
            0,
        ),
        (
            "new service attributes",
            UpdateOmniSloInput {
                service_attributes: Some(SloServiceAttributes {
                    service_name: "payments".to_string(),
                    ..Default::default()
                }),
                ..Default::default()
            },
            0,
        ),
        (
            "a replaced SLI",
            UpdateOmniSloInput {
                sli: Some(periods_sli(Some(5))),
                ..Default::default()
            },
            1,
        ),
        (
            "a replaced SLI beside a rename",
            UpdateOmniSloInput {
                name: Some("renamed-again".to_string()),
                sli: Some(events_sli()),
                ..Default::default()
            },
            1,
        ),
    ] {
        let before = omni
            .get_slo(&space_id, &created.slo_id)
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: GetOmniSlo failed: {error:?}"))
            .slo;
        omni.update_slo(&UpdateOmniSloInput {
            space_id: space_id.clone(),
            slo_id: created.slo_id.clone(),
            ..patch.clone()
        })
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: UpdateOmniSlo failed: {error:?}"));
        let after = omni
            .get_slo(&space_id, &created.slo_id)
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: GetOmniSlo failed: {error:?}"))
            .slo;

        assert_eq!(
            after.revision,
            before.revision + expected_revision_bump,
            "case {case:?}: expected revision {}, got {}",
            before.revision + expected_revision_bump,
            after.revision
        );
        let expected_name = patch.name.clone().unwrap_or(before.name.clone());
        assert_eq!(
            after.name, expected_name,
            "case {case:?}: expected name {expected_name:?}, got {:?}",
            after.name
        );
        let expected_description = patch.description.clone().or(before.description.clone());
        assert_eq!(
            after.description, expected_description,
            "case {case:?}: expected description {expected_description:?}, got {:?}",
            after.description
        );
        let expected_objective = format!(
            "{:?}",
            patch.objective.clone().unwrap_or(before.objective.clone())
        );
        assert_eq!(
            format!("{:?}", after.objective),
            expected_objective,
            "case {case:?}: expected objective {expected_objective}, got {:?}",
            after.objective
        );
        let expected_sli = format!("{:?}", patch.sli.clone().unwrap_or(before.sli.clone()));
        assert_eq!(
            format!("{:?}", after.sli),
            expected_sli,
            "case {case:?}: expected sli {expected_sli}, got {:?}",
            after.sli
        );
        // "Renaming never changes the sloId or the ARN."
        assert_eq!(
            (after.slo_id.as_str(), after.slo_arn.as_str()),
            (created.slo_id.as_str(), created.slo_arn.as_str()),
            "case {case:?}: expected the identity to survive the patch, got {:?}",
            (after.slo_id.clone(), after.slo_arn.clone())
        );
    }
}

/// RULE: a listing reports the space's SLOs in the order asked for, a page at a time,
/// and narrowed by the filters the model declares.
#[tokio::test]
async fn a_listing_pages_sorts_and_filters_the_spaces_slos() {
    let omni = Omni::new();
    let space_id = omni.space("listing").await;
    let mut ids = Vec::new();
    for name in ["alpha-slo", "beta-slo", "gamma-slo"] {
        let created = omni
            .create_slo(&create_input(
                &space_id,
                name,
                events_sli(),
                rolling_objective(99.9, 28),
            ))
            .await
            .expect("CreateOmniSlo mints the SLO")
            .slo;
        ids.push((name.to_string(), created.slo_id));
    }

    // Rows span the sort field and order the model declares, with the default taken by
    // omitting the member.
    for (case, sort_by, sort_order, expected) in [
        ("the default order", None, None, vec!["alpha-slo", "beta-slo", "gamma-slo"]),
        ("by name, ascending", Some("NAME"), Some("ASC"), vec!["alpha-slo", "beta-slo", "gamma-slo"]),
        ("by name, descending", Some("NAME"), Some("DESC"), vec!["gamma-slo", "beta-slo", "alpha-slo"]),
        // Every SLO of this store reports the same state, so a state sort falls back on
        // the name, which is what keeps the page a total order.
        ("by state, ascending", Some("STATE"), Some("ASC"), vec!["alpha-slo", "beta-slo", "gamma-slo"]),
    ] {
        let page = omni
            .list_slos(&ListOmniSlosInput {
                space_id: space_id.clone(),
                sort_by: sort_by.map(str::to_string),
                sort_order: sort_order.map(str::to_string),
                ..Default::default()
            })
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: ListOmniSlos failed: {error:?}"));
        let names: Vec<&str> = page.items.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(
            names, expected,
            "case {case:?}: expected {expected:?}, got {names:?}"
        );
        assert!(
            page.next_token.is_none(),
            "case {case:?}: expected no token for a complete page, got {:?}",
            page.next_token
        );
        // Every summary reports the state the read reports, and no definition.
        for item in &page.items {
            assert_eq!(
                item.state.as_ref().map(|state| state.value.as_str()),
                Some(SLO_STATE_NODATA),
                "case {case:?}: expected the summary to carry the reported state, got {:?}",
                item.state
            );
        }
    }

    // One page at a time: the token resumes the same sorted sequence, and the walk ends
    // without one.
    let mut walked: Vec<String> = Vec::new();
    let mut token = None;
    loop {
        let page = omni
            .list_slos(&ListOmniSlosInput {
                space_id: space_id.clone(),
                max_results: Some(2),
                next_token: token.clone(),
                ..Default::default()
            })
            .await
            .expect("ListOmniSlos answers each page");
        assert!(
            page.items.len() <= 2,
            "case {:?}: expected at most the page size asked for, got {}",
            "paging",
            page.items.len()
        );
        walked.extend(page.items.iter().map(|item| item.name.clone()));
        token = page.next_token;
        if token.is_none() {
            break;
        }
    }
    assert_eq!(
        walked,
        vec!["alpha-slo", "beta-slo", "gamma-slo"],
        "case {:?}: expected the whole sorted sequence across pages, got {walked:?}",
        "paging"
    );

    // A token this service did not mint for this listing names no resume point.
    expect_modelled_error(
        "a token of another collection",
        omni.list_slos(&ListOmniSlosInput {
            space_id: space_id.clone(),
            next_token: Some("not-a-token".to_string()),
            ..Default::default()
        })
        .await,
        400,
        "ValidationException",
    );

    // Rows span the filters `SloFilterCriteria` declares, each alone.
    let gamma_id = ids
        .iter()
        .find(|(name, _)| name == "gamma-slo")
        .map(|(_, id)| id.clone())
        .expect("the suite created gamma-slo");
    for (case, criteria, expected) in [
        (
            "a name prefix",
            omni::ops::types::SloFilterCriteria {
                name_prefix: Some("beta".to_string()),
                ..Default::default()
            },
            vec!["beta-slo"],
        ),
        (
            "an exact name set",
            omni::ops::types::SloFilterCriteria {
                names: Some(vec!["alpha-slo".to_string(), "gamma-slo".to_string()]),
                ..Default::default()
            },
            vec!["alpha-slo", "gamma-slo"],
        ),
        (
            "an id set",
            omni::ops::types::SloFilterCriteria {
                ids: Some(vec![gamma_id.clone()]),
                ..Default::default()
            },
            vec!["gamma-slo"],
        ),
        (
            "a state every SLO of this store is in",
            omni::ops::types::SloFilterCriteria {
                state_value: Some(vec![SLO_STATE_NODATA.to_string()]),
                ..Default::default()
            },
            vec!["alpha-slo", "beta-slo", "gamma-slo"],
        ),
        (
            "a state no SLO of this store is in",
            omni::ops::types::SloFilterCriteria {
                state_value: Some(vec!["OK".to_string()]),
                ..Default::default()
            },
            vec![],
        ),
    ] {
        let page = omni
            .list_slos(&ListOmniSlosInput {
                space_id: space_id.clone(),
                filter_criteria: Some(criteria),
                ..Default::default()
            })
            .await
            .unwrap_or_else(|error| panic!("case {case:?}: ListOmniSlos failed: {error:?}"));
        let names: Vec<&str> = page.items.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(
            names, expected,
            "case {case:?}: expected {expected:?}, got {names:?}"
        );
    }

    // "At most one of names, namePrefix and ids may be provided", and an enumerated
    // state arrives as text.
    for (case, criteria) in [
        (
            "two of the three exclusive filters",
            omni::ops::types::SloFilterCriteria {
                name_prefix: Some("alpha".to_string()),
                ids: Some(vec![gamma_id.clone()]),
                ..Default::default()
            },
        ),
        (
            "a state the model does not enumerate",
            omni::ops::types::SloFilterCriteria {
                state_value: Some(vec!["BREACHED".to_string()]),
                ..Default::default()
            },
        ),
    ] {
        expect_modelled_error(
            case,
            omni.list_slos(&ListOmniSlosInput {
                space_id: space_id.clone(),
                filter_criteria: Some(criteria),
                ..Default::default()
            })
            .await,
            400,
            "ValidationException",
        );
    }

    // So does a sort the model does not declare.
    for (case, sort_by, sort_order) in [
        ("a sort field the model does not declare", Some("CREATED_AT"), None),
        ("a sort order the model does not declare", None, Some("ASCENDING")),
    ] {
        expect_modelled_error(
            case,
            omni.list_slos(&ListOmniSlosInput {
                space_id: space_id.clone(),
                sort_by: sort_by.map(str::to_string),
                sort_order: sort_order.map(str::to_string),
                ..Default::default()
            })
            .await,
            400,
            "ValidationException",
        );
    }
}

/// RULE: a delete is idempotent, and an SLO that alerts reference is refused with
/// `ConflictException` (409) unless the request forces it.
#[tokio::test]
async fn a_delete_is_idempotent_and_refuses_an_slo_an_alert_references_unless_forced() {
    let omni = Omni::new();
    let domain_id = omni.domain("delete").await;
    let space_id = omni.other_space("delete", &domain_id).await;
    let profile_id = omni.assumable_profile("delete", &domain_id, &space_id).await;

    // A delete of an id this space does not hold is a success that removed nothing.
    omni.delete_slo(&DeleteOmniSloInput {
        space_id: space_id.clone(),
        slo_id: MISSING_SLO_ID.to_string(),
        force: None,
    })
    .await
    .expect("a delete of an absent SLO succeeds");

    let slo_id = omni
        .create_slo(&create_input(
            &space_id,
            "referenced-slo",
            events_sli(),
            rolling_objective(99.9, 28),
        ))
        .await
        .expect("CreateOmniSlo mints the SLO")
        .slo
        .slo_id;
    let alert_id = omni
        .create_slo_alert(&space_id, &profile_id, "slo-alert", &slo_id)
        .await
        .expect("an alert is built on the SLO");

    let refused = omni
        .delete_slo(&DeleteOmniSloInput {
            space_id: space_id.clone(),
            slo_id: slo_id.clone(),
            force: None,
        })
        .await;
    expect_modelled_error(
        "an SLO one alert references",
        refused,
        409,
        "ConflictException",
    );
    // The refusal names the SLO and how many alerts hold it, and never which: "The error
    // does not name the alerts."
    match omni
        .delete_slo(&DeleteOmniSloInput {
            space_id: space_id.clone(),
            slo_id: slo_id.clone(),
            force: Some(false),
        })
        .await
    {
        Err(error) => {
            let rendered = format!("{error:?}");
            let expected = slo_in_use_message(&slo_id, 1);
            assert!(
                rendered.contains(&expected),
                "case {:?}: expected the refusal to carry {expected:?}, got {rendered}",
                "the conflict wording"
            );
            assert!(
                rendered.contains(CONFLICT_TYPE_RESOURCE_IN_USE),
                "case {:?}: expected the conflict type, got {rendered}",
                "the conflict wording"
            );
            assert!(
                !rendered.contains(&alert_id),
                "case {:?}: expected the refusal to name no alert, got {rendered}",
                "the conflict wording"
            );
        }
        Ok(output) => panic!("expected a conflict, got Ok({output:?})"),
    }
    // The SLO is still there: a refused delete removes nothing.
    omni.get_slo(&space_id, &slo_id)
        .await
        .expect("a refused delete leaves the SLO where it was");

    omni.delete_slo(&DeleteOmniSloInput {
        space_id: space_id.clone(),
        slo_id: slo_id.clone(),
        force: Some(true),
    })
    .await
    .expect("a forced delete removes the SLO");
    expect_modelled_error(
        "a read after the forced delete",
        omni.get_slo(&space_id, &slo_id).await,
        404,
        "ResourceNotFoundException",
    );

    // "With force, the alerts are not changed": the alert is still there, reporting the
    // no-data state of a rule with nothing left to measure.
    let alert = GetAlert::new(Arc::clone(&omni.engine))
        .handle(
            GetAlertInput {
                space_id: space_id.clone(),
                alert_id: alert_id.clone(),
            },
            &omni.ctx(),
        )
        .await
        .expect("the alert outlives the SLO it was built on")
        .alert;
    assert_eq!(
        alert.state.as_ref().map(|state| state.value.as_str()),
        Some("NODATA"),
        "case {:?}: expected the alert to report its no-data state, got {:?}",
        "the alert after a forced delete",
        alert.state
    );
}

/// RULE: an alert built on an SLO measures an SLO of its OWN space, so a rule naming one
/// the space does not hold is refused and no alert is recorded.
#[tokio::test]
async fn an_alert_built_on_an_slo_needs_that_slo_in_its_space() {
    let omni = Omni::new();
    let domain_id = omni.domain("slo alerts").await;
    let space_id = omni.other_space("slo alerts", &domain_id).await;
    let profile_id = omni
        .assumable_profile("slo alerts", &domain_id, &space_id)
        .await;
    let other_space_id = omni.space("slo alerts").await;
    let elsewhere = omni
        .create_slo(&create_input(
            &other_space_id,
            "another-spaces-slo",
            events_sli(),
            rolling_objective(99.9, 28),
        ))
        .await
        .expect("CreateOmniSlo mints the SLO")
        .slo
        .slo_id;

    for (case, slo_id) in [
        ("an SLO id nothing holds", MISSING_SLO_ID.to_string()),
        ("an SLO of another space", elsewhere.clone()),
    ] {
        let refused = omni
            .create_slo_alert(&space_id, &profile_id, "refused-alert", &slo_id)
            .await;
        expect_modelled_error(case, refused, 404, "ResourceNotFoundException");
    }

    let slo_id = omni
        .create_slo(&create_input(
            &space_id,
            "this-spaces-slo",
            events_sli(),
            rolling_objective(99.9, 28),
        ))
        .await
        .expect("CreateOmniSlo mints the SLO")
        .slo
        .slo_id;
    let alert_id = omni
        .create_slo_alert(&space_id, &profile_id, "accepted-alert", &slo_id)
        .await
        .expect("an alert on an SLO of its own space is created");
    let alert = GetAlert::new(Arc::clone(&omni.engine))
        .handle(
            GetAlertInput {
                space_id: space_id.clone(),
                alert_id: alert_id.clone(),
            },
            &omni.ctx(),
        )
        .await
        .expect("GetAlert answers from the same store")
        .alert;
    // "GetAlert returns the rule as written": the SLO the rule names comes back.
    match &alert.rule {
        Rule::sloRule(rule) => assert_eq!(
            rule.slo_id.as_deref(),
            Some(slo_id.as_str()),
            "case {:?}: expected the rule to name the SLO it was built on, got {:?}",
            "the rule as written",
            rule.slo_id
        ),
        other => panic!(
            "case {:?}: expected an SLO rule, got {other:?}",
            "the rule as written"
        ),
    }
}
