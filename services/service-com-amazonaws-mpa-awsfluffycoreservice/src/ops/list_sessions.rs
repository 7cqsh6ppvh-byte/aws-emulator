// SPDX-License-Identifier: CC0-1.0

//! @op ListSessions
//! Enumerates the approval sessions of ONE team, in initiation order, out of
//! [`crate::state`].
//!
//! Every member of a reported entry is read off the record the model documents it
//! against. All but one are the [`crate::state::Session`] record
//! `StartApprovalTeamBaseline` wrote, so a listed session can never disagree with what
//! `GetSession` reports for the same ARN. The exception is `Description`: this shape's
//! member is documented "Description for the team.", where `GetSession`'s is
//! "Description for the session.", so it carries the description of the team the listing
//! is scoped to — the value `GetApprovalTeam` and `ListApprovalTeams` report.
//!
//! `ApprovalTeamArn` names the team whose sessions are asked for, so this read is
//! ARN-addressed like every other of this service: a value that is not a well-formed MPA
//! approval-team ARN is refused 400 with the one malformed-ARN sentence, an ARN outside
//! the caller's account 403, both BEFORE the lookup and in that order
//! ([`crate::state::addressed_arn::screen_approval_team_arn`]), and one the store does not
//! hold earns `ResourceNotFoundException` (404) with the one not-found sentence this
//! service states.
//!
//! `NextToken` is this listing's own: it names this listing — this operation, for THIS
//! team — and the initiation-order position of the last session the previous page
//! returned, so the next page is every matching session ordered after it; a client
//! paging with any `MaxResults` sees each session exactly once. A token this listing did
//! not hand out — one it cannot read, one another listing (or another team's sessions)
//! issued, or one naming a position this team holds no session at — earns
//! `ValidationException` (400) rather than an empty page.
//!
//! Which of those a token is is decided against the TEAM's sessions, never against the
//! narrower set this request's `Filters` admit: the token names a session of this team at
//! the position it names, so it stays resumable while that session is the team's, whatever
//! the filters now admit and however the session's status has moved since the page that
//! handed the token out.
//!
//! ## Filters
//!
//! `Filters` narrows the listing: a session is reported only when it satisfies EVERY
//! filter the request carries. `Filter$FieldName`'s documentation names the three fields
//! this operation supports — `ActionName`, `SessionStatus` and `InitiationTime` — and
//! `Filter$Operator`'s names the operators each one takes: `EQ | NE | CONTAINS |
//! NOT_CONTAINS` for `ActionName`, `EQ | NE` for `SessionStatus` and `GT | LT | GTE |
//! LTE | BETWEEN` for `InitiationTime`, whose `BETWEEN` value is two instants written
//! `a AND b` (`AND` case-insensitive) and is inclusive of both.
//!
//! A filter this operation cannot apply is REFUSED with `ValidationException` (400)
//! rather than ignored, so a client never reads a page as narrowed when it was not: one
//! of the other `FilterField` tokens the shared enum declares, an operator the named
//! field does not take, a filter leaving out `FieldName`, `Operator` or `Value` — or
//! carrying one of them as the EMPTY string, which states no question any more than
//! leaving it out does — a `SessionStatus` value outside that enum's own token catalog,
//! and a time value that names no instant are each a refusal naming the member at fault.
//! `Filter$Value` is a plain string, so the instant in a time filter is read here rather
//! than by the protocol: the civil part is parsed by the library and shifted by the UTC
//! offset the one shared reader (`service_common::rfc3339::split_utc_offset`) reports, so
//! a numeric offset names the same instant as the `Z` form.
//!
//! `@readonly`: see the note in `get_approval_team.rs` for why
//! [`crate::state::ComAmazonawsMpaAwsfluffycoreserviceState::materialize_due`] is not a
//! write of this handler's own.
//!
//! ## Shape of an operation
//!
//! Each operation is a struct that owns the shared engine and implements
//! [`smithy_server_runtime::Operation`]. The framework constructs one per service via
//! `ListSessions::new(engine)` and drives it through the centralized request walk:
//! deserialize → validate → `handle` → serialize. You write ONLY the `handle` body.
//!
//! ## Reaching this service's state
//!
//! The engine is held on `self` (constructor-injected), NOT passed per request — so
//! engine access is guaranteed by the time any request runs. Reach the store through
//! [`crate::state::service_state`] and read and write it through the guard it hands back:
//!
//! ```ignore
//!     let state = crate::state::service_state(&*self.engine)
//!         .ok_or(/* a modelled server error */)?;
//!     state.lock().your_field = /* ... */;
//! ```
//!
//! `ctx` ([`smithy_server_runtime::OperationContext`]) carries request metadata only —
//! headers, URI, method, and anything middleware placed in `ctx.parts().extensions`.
//! The engine is NOT reached through `ctx`.
//!
//! @generated by the emulator core scaffold op-stub generator.
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ---
//!
//! # Modeled contract for `ListSessions`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-mpa-awsfluffycoreservice/smithy-model/com-amazonaws-mpa-awsfluffycoreservice.json")
//! ```
//!
//! Returns a list of approval sessions. For more information, see Session in the
//! Multi-party approval User Guide.
//!
//! ## Input
//!
//! * `ApprovalTeamArn` (ApprovalTeamArn, len 20..2048, pattern
//!   ^arn:aws(-[^:]+)?:mpa:[a-z0-9-]{1,20}:[0-9]{12}:approval-team/[a-zA-Z0-9._-]+$)
//!   **required** — Amazon Resource Name (ARN) for the approval team.
//! * `Filters` (Filters, len 0..10) — An array of Filter objects. Contains the filter to
//!   apply when listing sessions.
//! * `MaxResults` (MaxResults, range 1..20, default 20) **required** — The maximum number of
//!   items to return in the response. If more results exist than the specified MaxResults
//!   value, a token is included in the response so that you can retrieve the remaining
//!   results.
//! * `NextToken` (Token, len ..4096) — If present, indicates that more output is available
//!   than is included in the current response. Use this value in the NextToken request
//!   parameter in a next call to the operation to get more output. You can repeat this until
//!   the NextToken response element returns null.
//!
//! ## Output
//!
//! * `NextToken` (Token, len ..4096) — If present, indicates that more output is available
//!   than is included in the current response. Use this value in the NextToken request
//!   parameter in a next call to the operation to get more output. You can repeat this until
//!   the NextToken response element returns null.
//! * `Sessions` (ListSessionsResponseSessions, len ..20) — An array of
//!   ListSessionsResponseSession objects. Contains details for the sessions.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 403) — You do not have sufficient access to perform this
//!   action. Check your permissions, and try again.
//! * `InternalServerException` (HTTP 500) — The service encountered an internal error. Try
//!   your request again. If the problem persists, contact Amazon Web Services Support.
//! * `ResourceNotFoundException` (HTTP 404) — The specified resource doesn't exist. Check the
//!   resource ID, and try again.
//! * `ThrottlingException` (HTTP 429) — The request was denied due to request throttling.
//! * `ValidationException` (HTTP 400) — The input fails to satisfy the constraints specified
//!   by an Amazon Web Services service.

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `ListSessionsError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-mpa-awsfluffycoreservice.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `ListSessionsError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
#[smithy_macros::operation_error("com.amazonaws.mpa#ListSessions")]
#[derive(Debug)]
pub enum ListSessionsErrorModeled {
    AccessDeniedException(AccessDeniedException),
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
    ThrottlingException(ThrottlingException),
    ValidationException(ValidationException),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::list_sessions::ListSessionsError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type ListSessionsError = crate::scaffolded::Scaffolded<ListSessionsErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<ListSessionsErrorModeled> for ListSessionsError {
    fn from(modeled: ListSessionsErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `ListSessions` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct ListSessions<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> ListSessions<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for ListSessions<Eng>
{
    type Input = ListSessionsInput;
    type Output = ListSessionsOutput;
    type Error = ListSessionsError;

    const NAME: &'static str = "ListSessions";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::LIST_SESSIONS_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::LIST_SESSIONS_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        // Every member of this answer comes off the stored sessions; nothing in the
        // request's metadata narrows it.
        let _ = ctx;
        // Both classes the `ApprovalTeamArn` this listing is scoped to can be refused for,
        // in the ONE order this service decides them
        // (`crate::state::addressed_arn::screen_approval_team_arn`): the ARN GRAMMAR first
        // (400, the one sentence this service states for the malformed-ARN class, raised
        // HERE rather than at the framework's constraint boundary so it reaches the caller
        // on the modelled `ValidationException`'s own `Message` member), then the ACCOUNT
        // BOUNDARY (403, whatever is stored under the ARN, so a client can tell "not
        // permitted" from "does not exist").
        crate::state::addressed_arn::screen_approval_team_arn(
            Self::NAME,
            &input.approval_team_arn,
        )
        .map_err(|refusal| match refusal {
            crate::state::ResourceArnRefusal::Invalid(exception) => {
                ListSessionsErrorModeled::ValidationException(exception)
            }
            crate::state::ResourceArnRefusal::Denied(exception) => {
                ListSessionsErrorModeled::AccessDeniedException(exception)
            }
        })?;
        let store = crate::state::service_state(&*self.engine).ok_or_else(|| {
            ListSessionsError::Modeled(ListSessionsErrorModeled::InternalServerException(
                InternalServerException {
                    message: "the approval-team store is unavailable".to_string(),
                },
            ))
        })?;

        // The filters are read before any session is: a request carrying one this
        // operation cannot apply is refused, never answered with a page that silently
        // ignored it. The order of the three refusals is deliberate: the ACCOUNT
        // boundary above answers first, so a caller outside the account learns nothing
        // about this request's shape; then the request's own shape (its filters and its
        // token); then, below, whether the team exists.
        let predicates = compile_filters(input.filters.as_deref().unwrap_or_default())?;

        // The token is this service's own: it names THIS listing and the initiation-order
        // position the next page starts after, read by the one token reader this
        // service's listings share ([`crate::state::token_position`]). Its grammar is
        // read HERE, with the request's other shape, so a value that is no token of this
        // listing's is refused before the team is resolved; that the position was handed
        // out is decided below, against the sessions themselves.
        let after = crate::state::token_position(
            crate::state::Listing::Sessions {
                approval_team_arn: &input.approval_team_arn,
            },
            input.next_token.as_deref(),
        )
        .map_err(ListSessionsErrorModeled::ValidationException)?;

        let mut state = store.lock();
        state.materialize_due(::std::time::SystemTime::now());

        // Resolving the team here serves two purposes: a team this store does not hold
        // is not found, and the team record carries the description a listed entry
        // reports (see `entry`).
        let team_description = match state.team(&input.approval_team_arn) {
            Some(team) => team.description.clone(),
            None => {
                // The one message this service answers every resource lookup that
                // resolves to nothing with: a service constant that names neither the
                // operation nor the ARN asked for (`crate::state::resource_not_found`).
                return Err(ListSessionsErrorModeled::ResourceNotFoundException(
                    crate::state::resource_not_found(),
                )
                .into());
            }
        };

        // The sessions this request asks for, in initiation order, cut into a page by
        // the one paging rule this service's record listings share — which refuses a
        // position no page of this listing handed out rather than answering a page.
        //
        // The TEAM's sessions are what that rule is handed, with the request's filters
        // as the question it asks of each one
        // ([`crate::state::page_after_seq_where`]): the token's provenance is decided
        // against the sessions this listing pages over, so a filter — which narrows what
        // this one request reports and nothing about which tokens this listing issued —
        // can never turn a token this listing handed out into one it refuses.
        let page = crate::state::page_after_seq_where(
            crate::state::Listing::Sessions {
                approval_team_arn: &input.approval_team_arn,
            },
            state.team_sessions_in_initiation_order(&input.approval_team_arn),
            |session| {
                predicates
                    .iter()
                    .all(|predicate| predicate.matches(session))
            },
            after,
            input.max_results,
        )
        .map_err(ListSessionsErrorModeled::ValidationException)?;

        Ok(ListSessionsOutput {
            sessions: Some(
                page.records
                    .iter()
                    .copied()
                    .map(|session| entry(session, &team_description))
                    .collect(),
            ),
            next_token: page.next_token,
        })
    }
}

/// One `ListSessions` entry for a stored session, read member by member off the record
/// `GetSession` reports from, so the two reads cannot disagree — except for the one
/// member this shape documents against ANOTHER record: `Description`, which the model
/// states is the approval team's, passed in as `team_description`.
fn entry(
    session: &crate::state::Session,
    team_description: &str,
) -> ListSessionsResponseSession {
    ListSessionsResponseSession {
        session_arn: Some(session.arn.clone()),
        approval_team_name: Some(session.approval_team_name.clone()),
        approval_team_arn: Some(session.approval_team_arn.clone()),
        initiation_time: Some(::aws_smithy_types::DateTime::from(session.initiation_time)),
        expiration_time: Some(::aws_smithy_types::DateTime::from(session.expiration_time)),
        completion_time: session
            .completion_time
            .map(::aws_smithy_types::DateTime::from),
        // `ListSessionsResponseSession$Description` is documented "Description for the
        // team.", NOT "Description for the session." like `GetSessionResponse$Description`
        // is: this member carries the description of the team whose sessions are listed —
        // reported exactly as the two team reads report it (`GetApprovalTeam`,
        // `ListApprovalTeams`). A team always has one: it is required when the team is
        // created and `Description` is `length(min: 1, …)`.
        description: Some(team_description.to_string()),
        // The action the session approves is fixed by what it was started FOR
        // (`crate::state::SessionKind`), not by anything in this request.
        action_name: Some(session.kind.action_name().to_string()),
        protected_resource_arn: Some(session.protected_resource_arn.clone()),
        requester_service_principal: Some(session.requester_service_principal.clone()),
        requester_principal_arn: Some(session.requester_principal_arn.clone()),
        requester_region: Some(session.requester_region.clone()),
        requester_account_id: Some(session.requester_account_id.clone()),
        status: Some(session.status.as_wire().to_string()),
        status_code: session.status_code.map(|code| code.as_wire().to_string()),
        status_message: session.status_message.clone(),
        action_completion_strategy: Some(session.action_completion_strategy.as_wire().to_string()),
        // `AdditionalSecurityRequirements` is `length(min: 0, …)`: a session with no
        // extra requirement reports the empty list it recorded.
        additional_security_requirements: Some(
            session
                .additional_security_requirements
                .iter()
                .map(|requirement| requirement.as_wire().to_string())
                .collect(),
        ),
    }
}

/// The `FilterField` token naming the protected operation a session approves.
const ACTION_NAME_FIELD: &str = "ActionName";

/// The `FilterField` token naming a session's status.
const SESSION_STATUS_FIELD: &str = "SessionStatus";

/// The `FilterField` token naming the instant a session was initiated.
const INITIATION_TIME_FIELD: &str = "InitiationTime";

/// The filters `ListSessions` supports, as `Filter$FieldName`'s documentation lists them
/// ("The supported filters for ListSessions are: ActionName, SessionStatus, and
/// InitiationTime"). The other tokens the shared `FilterField` enum declares
/// (`ApprovalTeamName`, `Vote`, `VotingTime`) belong to other requests.
const SUPPORTED_FIELDS: &[&str] = &[
    ACTION_NAME_FIELD,
    SESSION_STATUS_FIELD,
    INITIATION_TIME_FIELD,
];

/// The operators `ActionName` takes, from `Filter$Operator`'s documentation.
const ACTION_NAME_OPERATORS: &[&str] = &["EQ", "NE", "CONTAINS", "NOT_CONTAINS"];

/// The operators `SessionStatus` takes, from `Filter$Operator`'s documentation.
const SESSION_STATUS_OPERATORS: &[&str] = &["EQ", "NE"];

/// The operators `InitiationTime` takes, from `Filter$Operator`'s documentation.
const INITIATION_TIME_OPERATORS: &[&str] = &["GT", "LT", "GTE", "LTE", "BETWEEN"];

/// The operator whose value names TWO instants.
const BETWEEN_OPERATOR: &str = "BETWEEN";

/// The separator between a `BETWEEN` filter's two values: "specify values in the format
/// `a AND b` (`AND` is case-insensitive)" (`Filter$Value`).
const BETWEEN_SEPARATOR: &str = " AND ";

/// Which member of a stored session a text filter reads.
#[derive(Debug, Clone, Copy)]
enum TextField {
    ActionName,
    SessionStatus,
}

/// How a text filter compares its value with that member.
#[derive(Debug, Clone, Copy)]
enum TextComparison {
    Equal,
    NotEqual,
    Contains,
    NotContains,
}

/// Which side of an instant an `InitiationTime` filter admits, and whether the instant
/// itself is in.
#[derive(Debug, Clone, Copy)]
enum TimeBound {
    After,
    AtOrAfter,
    Before,
    AtOrBefore,
}

/// One compiled `Filter`: the question it asks of a stored session.
#[derive(Debug, Clone)]
enum Predicate {
    Text {
        field: TextField,
        comparison: TextComparison,
        value: String,
    },
    Time {
        bound: TimeBound,
        at: ::std::time::SystemTime,
    },
    /// `BETWEEN`, which is inclusive of both values it names.
    Between {
        from: ::std::time::SystemTime,
        to: ::std::time::SystemTime,
    },
}

impl Predicate {
    /// Whether this session satisfies the filter.
    fn matches(&self, session: &crate::state::Session) -> bool {
        match self {
            Self::Text {
                field,
                comparison,
                value,
            } => {
                let subject = match field {
                    TextField::ActionName => session.kind.action_name(),
                    TextField::SessionStatus => session.status.as_wire(),
                };
                let value = value.as_str();
                match comparison {
                    TextComparison::Equal => subject == value,
                    TextComparison::NotEqual => subject != value,
                    TextComparison::Contains => subject.contains(value),
                    TextComparison::NotContains => !subject.contains(value),
                }
            }
            Self::Time { bound, at } => match bound {
                TimeBound::After => session.initiation_time > *at,
                TimeBound::AtOrAfter => session.initiation_time >= *at,
                TimeBound::Before => session.initiation_time < *at,
                TimeBound::AtOrBefore => session.initiation_time <= *at,
            },
            // A range whose lower value is above its upper one admits nothing, which is
            // what an inclusive `a..=b` with `a > b` means; it is not a refusal.
            Self::Between { from, to } => {
                session.initiation_time >= *from && session.initiation_time <= *to
            }
        }
    }
}

/// Compile every filter the request carries, refusing the first one this operation cannot
/// apply. A session has to satisfy all of them, so the order they are applied in does not
/// change the answer.
fn compile_filters(filters: &[Filter]) -> Result<Vec<Predicate>, ListSessionsError> {
    filters
        .iter()
        .enumerate()
        .map(|(index, filter)| compile_filter(index, filter))
        .collect()
}

/// Compile the filter at `index`, or refuse it with `ValidationException` (400).
fn compile_filter(index: usize, filter: &Filter) -> Result<Predicate, ListSessionsError> {
    // All three members are `@optional` in the model, so absence — and, under the
    // empty-is-absent rule `required` applies, the empty string — reaches here; a filter
    // stating no question for any of them states no question to ask.
    let field = required(index, "FieldName", filter.field_name.as_deref())?;
    let operator = required(index, "Operator", filter.operator.as_deref())?;
    let value = required(index, "Value", filter.value.as_deref())?;
    match field {
        ACTION_NAME_FIELD => Ok(Predicate::Text {
            field: TextField::ActionName,
            comparison: text_comparison(index, field, operator, ACTION_NAME_OPERATORS)?,
            value: value.to_string(),
        }),
        SESSION_STATUS_FIELD => Ok(Predicate::Text {
            field: TextField::SessionStatus,
            comparison: text_comparison(index, field, operator, SESSION_STATUS_OPERATORS)?,
            // `SessionStatus` is an ENUM, so a value outside its token catalog names no
            // status any session can be in: refused like every other filter this
            // operation cannot apply, rather than answered with a narrowing nothing (for
            // `EQ`) or everything (for `NE`) satisfies.
            value: declared_status(index, value)?.to_string(),
        }),
        INITIATION_TIME_FIELD => time_predicate(index, operator, value),
        other => Err(validation(format!(
            "Filters[{index}].FieldName '{other}' is not a filter ListSessions supports; \
             the supported filters are {}.",
            SUPPORTED_FIELDS.join(", ")
        ))),
    }
}

/// A `SessionStatus` filter's value, when it is a token that enum declares.
///
/// The catalog is the model's own, as the generated `SESSION_STATUS_VALUES` list renders
/// it, so this reader cannot fall behind the enum.
fn declared_status(index: usize, value: &str) -> Result<&str, ListSessionsError> {
    if SESSION_STATUS_VALUES.contains(&value) {
        return Ok(value);
    }
    Err(validation(format!(
        "Filters[{index}].Value '{value}' is not a status a session can be in; the \
         {SESSION_STATUS_FIELD} filter accepts {}.",
        SESSION_STATUS_VALUES.join(" | ")
    )))
}

/// One member of a filter, or the refusal naming the one that states no question.
///
/// An optional request string that arrives EMPTY is read as ABSENT, the one rule this
/// crate applies to every optional string a request may leave out (`NextToken` in
/// `crate::state::token_position`, `ClientToken` in the two creates): the empty string
/// asks nothing of a session, so a filter carrying it is refused like one leaving the
/// member out rather than applied as a comparison that narrows to everything (`NE`,
/// `CONTAINS`) or to nothing (`EQ`, `NOT_CONTAINS`). `FieldName` and `Operator` target
/// enums, whose modelled constraint already refuses a token no catalog declares, so the
/// member this reading decides is in practice `Value`, which the model holds to a maximum
/// length only.
fn required<'a>(
    index: usize,
    member: &str,
    value: Option<&'a str>,
) -> Result<&'a str, ListSessionsError> {
    value.filter(|value| !value.is_empty()).ok_or_else(|| {
        validation(format!(
            "Filters[{index}].{member} is required for the filter to be applied."
        ))
    })
}

/// The comparison `operator` asks for, when the field takes it.
///
/// One decision rather than two: the operator is read AND held to the field's own
/// catalog in a single step, so no arm can answer a comparison the field does not take.
fn text_comparison(
    index: usize,
    field: &str,
    operator: &str,
    supported: &[&str],
) -> Result<TextComparison, ListSessionsError> {
    match operator {
        "EQ" => Some(TextComparison::Equal),
        "NE" => Some(TextComparison::NotEqual),
        "CONTAINS" => Some(TextComparison::Contains),
        "NOT_CONTAINS" => Some(TextComparison::NotContains),
        _ => None,
    }
    .filter(|_| supported.contains(&operator))
    .ok_or_else(|| unsupported_operator(index, field, operator, supported))
}

/// The `InitiationTime` predicate `operator` and `value` ask for.
fn time_predicate(
    index: usize,
    operator: &str,
    value: &str,
) -> Result<Predicate, ListSessionsError> {
    if operator == BETWEEN_OPERATOR {
        let Some((from, to)) = split_between(value) else {
            return Err(validation(format!(
                "Filters[{index}].Value must name two values in the form 'a AND b' for the \
                 {BETWEEN_OPERATOR} operator."
            )));
        };
        return Ok(Predicate::Between {
            from: filter_instant(index, from)?,
            to: filter_instant(index, to)?,
        });
    }
    // The same one-step reading as the text comparisons above: an operator this field
    // does not take has no bound to stand for.
    let bound = match operator {
        "GT" => Some(TimeBound::After),
        "GTE" => Some(TimeBound::AtOrAfter),
        "LT" => Some(TimeBound::Before),
        "LTE" => Some(TimeBound::AtOrBefore),
        _ => None,
    }
    .filter(|_| INITIATION_TIME_OPERATORS.contains(&operator))
    .ok_or_else(|| {
        unsupported_operator(
            index,
            INITIATION_TIME_FIELD,
            operator,
            INITIATION_TIME_OPERATORS,
        )
    })?;
    Ok(Predicate::Time {
        bound,
        at: filter_instant(index, value)?,
    })
}

/// Split a `BETWEEN` value into the two values it names, around the `AND` separator its
/// documentation states, which is case-insensitive.
fn split_between(value: &str) -> Option<(&str, &str)> {
    // `to_ascii_uppercase` rewrites ASCII bytes in place and leaves every other byte
    // alone, so an index into it is the same byte index — and the same character
    // boundary — in the original text.
    let folded = value.to_ascii_uppercase();
    let at = folded.find(BETWEEN_SEPARATOR)?;
    Some((
        value.get(..at)?.trim(),
        value.get(at + BETWEEN_SEPARATOR.len()..)?.trim(),
    ))
}

/// The instant a filter value names, or the refusal naming the member at fault.
///
/// `Filter$Value` is a plain string, so no modelled timestamp reader has run on it, and
/// the reader the framework uses accepts the `Z` form only. The zone suffix is therefore
/// read through the ONE shared reader (`service_common::rfc3339::split_utc_offset`) and
/// the civil part is handed to the library, which keeps the calendar conversion (month
/// lengths, leap years, a fractional second) out of this operation. That reader is total
/// over arbitrary text, so a value naming no instant is refused here.
fn filter_instant(index: usize, value: &str) -> Result<::std::time::SystemTime, ListSessionsError> {
    instant_named_by(value).ok_or_else(|| {
        validation(format!(
            "Filters[{index}].Value must be an ISO 8601 date-time, like \
             '2026-01-01T00:00:00Z', for the {INITIATION_TIME_FIELD} filter."
        ))
    })
}

/// The instant an ISO 8601 date-time names, or `None` for text naming none.
///
/// TOTAL over arbitrary text: the value comes straight off the wire. A value carrying no
/// zone suffix at all names no instant, since the same civil text stands for a different
/// instant in every zone.
fn instant_named_by(value: &str) -> Option<::std::time::SystemTime> {
    let (civil, offset_seconds) = ::service_common::rfc3339::split_utc_offset(value)?;
    let civil = ::aws_smithy_types::DateTime::from_str(
        &format!("{civil}Z"),
        ::aws_smithy_types::date_time::Format::DateTime,
    )
    .ok()?;
    let civil = ::std::time::SystemTime::try_from(civil).ok()?;
    // The instant is the civil reading shifted BACK by the offset the text declares:
    // 10:00+02:00 is 08:00 UTC.
    let shift = ::std::time::Duration::from_secs(offset_seconds.unsigned_abs());
    if offset_seconds < 0 {
        civil.checked_add(shift)
    } else {
        civil.checked_sub(shift)
    }
}

/// The refusal for an operator the named field does not take.
fn unsupported_operator(
    index: usize,
    field: &str,
    operator: &str,
    supported: &[&str],
) -> ListSessionsError {
    validation(format!(
        "Filters[{index}].Operator '{operator}' is not supported for the {field} filter; \
         the supported operators are {}.",
        supported.join(" | ")
    ))
}

/// This operation's modelled `ValidationException` (400), its message held to the bound
/// the member declares (`crate::state::bounded_message`): a filter refusal quotes the
/// `Filter$Value` the request carried, and that member's own `@length(max: 1000)` is the
/// WHOLE length `ValidationException$Message` allows.
fn validation(message: String) -> ListSessionsError {
    ListSessionsError::Modeled(ListSessionsErrorModeled::ValidationException(
        ValidationException {
            message: crate::state::bounded_message(message),
        },
    ))
}
