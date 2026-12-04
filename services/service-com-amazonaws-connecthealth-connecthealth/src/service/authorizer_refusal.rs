// SPDX-License-Identifier: CC0-1.0

//! The FRONT DOOR of the patient-insights runtime endpoint: how it refuses a call whose
//! domain it cannot authorize, and how it words a refusal of the call's own values.
//!
//! `GetPatientInsightsJob` and `StartPatientInsightsJob` are not served on this service's
//! regional control-plane host: both carry `endpoint.hostPrefix "runtime."`
//! (`smithy_query(query="operation",operation="GetPatientInsightsJob,StartPatientInsightsJob",model_path="services/service-com-amazonaws-connecthealth-connecthealth/smithy-model/com-amazonaws-connecthealth-connecthealth.json")`),
//! and that host puts a layer in front of the operations: it RESOLVES the domain the
//! request addresses before any value of the request is judged, and refuses a caller it
//! cannot resolve one for itself.
//!
//! RECORDED behaviour, and the rule this module keeps:
//!
//! * the refusal is an AUTHORIZATION refusal, answered with HTTP
//!   [`AUTHORIZER_REFUSAL_STATUS`] — a status this model declares on no shape at all, which
//!   is what tells a client the layer that answered is not the service behind it — under the
//!   wire code [`AUTHORIZER_REFUSAL_CODE`], carrying its sentence under
//!   [`AUTHORIZER_DETAIL_KEY`];
//! * the sentence is FIXED, and there is ONE per question the layer asks — the two are not
//!   interchangeable: [`DOMAIN_NOT_VALID_MESSAGE`] when the layer can tell the id names no
//!   domain of this service AT ALL, and [`DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE`] when it
//!   names one this account cannot reach now. WHICH questions a path asks is itself
//!   recorded ([`UnresolvedDomain`]): the READ path asks whether the value is a domain id
//!   (outside what `DomainId` declares — the first sentence) and then whether it resolves
//!   (it does not — the second, whatever that id's history), while the path that would
//!   START work under the domain asks one question more, because a job is written under a
//!   domain rather than read from one: an id no domain of this service was ever allocated
//!   under is no domain to start a job in and takes the FIRST sentence, and only an id this
//!   service did allocate and cannot reach now — its deletion completed, it is on its way
//!   out, or it lives in another Region — takes the second;
//! * neither sentence names anything read off the request, so probing ids through this
//!   endpoint discloses nothing about the domains an account holds: the account-scoped
//!   sentence is the same however the id stopped resolving;
//! * a refusal of the request's OWN values, which happens only once the domain is
//!   authorized, discloses no value the request carried: a value bound to the request URI is
//!   refused with the standard constraint clause naming the member and the requirement it
//!   failed and NOT the value ([`request_line_refusal`]), while a refusal naming a
//!   `@sensitive` member of the request BODY discloses nothing at all — not even that member's
//!   path — and takes this endpoint's one fixed sentence
//!   ([`body_refusal`], [`crate::service::error_detail::REQUEST_VALIDATION_FAILED_MESSAGE`]),
//!   the sentence the handler behind the door already states for the member it judges itself.
//!
//! WHY a wrapper and not one of this service's wording seams. The status is neither the
//! protocol's for a constraint refusal (400) nor any shape this model declares, and
//! [`smithy_server_runtime::Service::override_refusal`] can change neither the status nor
//! the ORDER the questions are asked in: it is handed the violations alone, after the
//! boundary walk has already refused the request, so a `domainId` outside its shape would be
//! answered as a bad request before this layer ever got to resolve it. So the layer is a
//! wrapper around the operation ([`DomainAuthorized`]), served from
//! `Service::override_operation`, which runs before the request is read at all — the order
//! the recording shows. The two WORDINGS behind it are the shared front door's
//! ([`::service_common::front_door::FrontDoor`]), which is the one place in this workspace
//! that can tell a value bound to the URI from a value in the body, because it reads each
//! violated member's own HTTP binding off the operation's input schema.
//!
//! The operations BEHIND the door keep the model's own answers: a job that does not resolve
//! under a domain that does is the modelled `ResourceNotFoundException`, and so is a domain
//! that stopped resolving between the door and the handler (the one window in which a
//! handler's own resolution can miss).
//!
//! The other three operations this model binds to the same `hostPrefix` —
//! `GetMedicalCodingJob`, `StartMedicalCodingJob` and `SubmitFeedback` — are left as they
//! are: nothing recorded shows how that host answers for them, and their handlers answer the
//! modelled `ResourceNotFoundException` for a domain they cannot resolve. This is the module
//! a recording of one of them would be served from.

use std::sync::Arc;

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse, StatusCode};
use ::aws_smithy_schema::Schema;
use ::aws_smithy_schema_server::envelope;
use ::aws_smithy_types::body::SdkBody;
use ::service_common::front_door::FrontDoor;
use ::service_common::validation::SubmittedEcho;
use ::smithy_server_runtime::{
    BoxFuture, ErasedOperation, Operation, OperationContext, OperationRoutingTable, Refused,
    Service, Violation,
};

/// The member a request names a domain by, spelled as the model spells it — which is also
/// the placeholder the `@http` URI pattern of each of these operations carries it in
/// (`/domain/{domainId}/patient-insights-job`).
const DOMAIN_ID_MEMBER: &str = "domainId";

/// The HTTP status the runtime host's authorization layer refuses a call with.
///
/// This model declares no shape with this `@httpError`
/// (`smithy_query(query="operation",operation="GetPatientInsightsJob")` lists 401, 400, 404,
/// 429 and 500), which is the point: the refusal is not one of the service's modelled
/// errors, it is the answer of the layer in FRONT of the service — so a client that
/// branches on the status routes it to credential and authorization handling rather than to
/// input correction.
pub const AUTHORIZER_REFUSAL_STATUS: u16 = 403;

/// The wire error code that refusal names, in `x-amzn-errortype` — the header `restJson1`
/// resolves an error shape from — and in the body's discriminator, as every error body of
/// this service carries it.
pub const AUTHORIZER_REFUSAL_CODE: &str = "AccessDeniedException";

/// The body member the refusal carries its sentence under.
///
/// RECORDED: the layer in front of this endpoint capitalises it, where the model spells the
/// member of its own exception shapes `message` — which is part of what tells a client this
/// refusal is not one of the service's own (`crate::service::exception_wire` holds the same
/// distinction for the planes that answer WITH a modelled shape).
pub const AUTHORIZER_DETAIL_KEY: &str = "Message";

/// The sentence the layer states for a value that names no domain of this service AT ALL —
/// one outside what `DomainId` declares, which the layer judges without reading any state,
/// and (on the path that would start work under the domain) one inside that shape which no
/// domain of this service was ever allocated under.
///
/// Wholly fixed text: it names neither the value the request supplied nor the member it was
/// supplied for, so it is no more an oracle than the sentence below. It is never stated for
/// an id this service DID allocate: telling a caller its id is not a domain when the domain
/// was its own and is merely gone would diagnose the wrong failure, which is what
/// [`UnresolvedDomain`] keeps apart.
pub const DOMAIN_NOT_VALID_MESSAGE: &str = "Domain is not valid.";

/// The sentence the layer states for a value that names a domain this account cannot reach
/// now: on the read path every domain id that resolves to nothing, and on the path that
/// would start work under the domain an id this service DID allocate a domain under whose
/// record this Region no longer holds live — the deletion completed, it is on its way out,
/// or the domain lives in another Region.
///
/// Wholly fixed text, and ONE sentence for every one of those cases on purpose: the layer in
/// front of the service decides the request against the resource it addresses BEFORE the
/// resource's existence is confirmed or denied, so a domain that has been deleted, one on
/// its way out and one live in another Region are indistinguishable to the caller and the
/// refusal is no oracle for the state of the domains an account holds. It names neither the
/// id nor the account, because the refusal is account-scoped authorization rather than an
/// existence answer.
pub const DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE: &str = "Domain cannot be found for this account.";

/// The media type this service renders a body in.
const JSON_CONTENT_TYPE: &str = "application/json";

/// The MODELLED bounds of `DomainId`, both ends, measured in CHARACTERS as `@length` on a
/// string is defined: `@length(min: 20, max: 25)`
/// (`smithy_query(query="shape",shape="DomainId",model_path="services/service-com-amazonaws-connecthealth-connecthealth/smithy-model/com-amazonaws-connecthealth-connecthealth.json")`).
///
/// Stated here because the layer that asks whether a value is a domain id runs BEFORE the
/// boundary walk that would otherwise apply the shape's own constraints.
const MIN_DOMAIN_ID_LEN: usize = 20;
const MAX_DOMAIN_ID_LEN: usize = 25;

/// The MODELLED `@pattern` of `DomainId`, from the same query: a `hai-` or `dom-` prefix
/// followed by at least one lowercase letter or digit.
///
/// The pattern SOURCE verbatim, run by the same regex engine the framework's own `@pattern`
/// check uses, so the layer and the boundary cannot read one value differently.
const DOMAIN_ID_PATTERN: &str = r"^(hai-|dom-)[a-z0-9]+$";

/// The error code a refusal of the request's own values carries: the shape this service's
/// model declares for invalid client input (`ValidationException`, `@error client`,
/// `@httpError 400`), which is the code the framework's own clause already carries — so
/// wording the sentence leaves what a client branches on untouched.
const VALIDATION_EXCEPTION_CODE: &str = "ValidationException";

/// Whether `domain_id` satisfies the rules `DomainId` declares: within
/// [`MIN_DOMAIN_ID_LEN`]..=[`MAX_DOMAIN_ID_LEN`] characters and matching
/// [`DOMAIN_ID_PATTERN`].
///
/// The compiled pattern is built once and shared ([`std::sync::LazyLock`]), as the
/// framework's own `@pattern` check caches its regexes, so one request never pays for a
/// compile. A pattern that does not compile is a bug in the constant above rather than in
/// the request, so it is treated as matching — exactly what the framework's check does with
/// an unparseable model pattern, rather than refusing every caller.
#[must_use]
pub fn within_domain_id_shape(domain_id: &str) -> bool {
    static DOMAIN_ID: std::sync::LazyLock<Option<::regex::Regex>> =
        std::sync::LazyLock::new(|| ::regex::Regex::new(DOMAIN_ID_PATTERN).ok());
    let characters = domain_id.chars().count();
    (MIN_DOMAIN_ID_LEN..=MAX_DOMAIN_ID_LEN).contains(&characters)
        && DOMAIN_ID
            .as_ref()
            .is_none_or(|pattern| pattern.is_match(domain_id))
}

/// What an unresolvable `domainId` earns on one path of this endpoint: which sentence a
/// value inside `DomainId`'s own shape that resolves to no live domain of this account is
/// refused with.
///
/// RECORDED, and not the same on both paths this endpoint serves, which is why it is a
/// property of the served operation rather than one rule inside the layer: reading a job
/// under a domain answers the account-scoped sentence for every id that resolves to
/// nothing, while STARTING one — the call that would write state under the domain — answers
/// the account-scoped sentence only for an id this service really allocated a domain under,
/// and the not-a-domain sentence for an id no domain of this service ever had. The
/// discrimination is by the service's own ALLOCATION history
/// (`crate::state::ComAmazonawsConnecthealthConnecthealthState::has_allocated_domain`) and
/// not by anything about the request, so two ids of the same form earn different sentences
/// exactly when their histories differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnresolvedDomain {
    /// Every domain id that resolves to no live domain of this account takes
    /// [`DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE`], whatever this service's history with it.
    AccountScoped,
    /// An id this service allocated a domain under takes
    /// [`DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE`]; one it never allocated takes
    /// [`DOMAIN_NOT_VALID_MESSAGE`], because there is no domain of this service to start
    /// work in.
    AllocationScoped,
}

impl UnresolvedDomain {
    /// The sentence this path states for an id inside `DomainId`'s shape that resolves to no
    /// live domain of this account, given whether this service ever allocated a domain
    /// under that id.
    #[must_use]
    pub fn sentence(self, allocated: bool) -> &'static str {
        match self {
            Self::AccountScoped => DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
            Self::AllocationScoped if allocated => DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
            Self::AllocationScoped => DOMAIN_NOT_VALID_MESSAGE,
        }
    }
}

/// The authorization layer's answer, carrying `message`: the status it refuses with, the
/// wire code in the header a client resolves an error from, and a body naming that code and
/// the one fixed sentence under the key the layer writes it at.
///
/// Built here rather than through the framework's refusal renderer because that renderer
/// takes the status from the protocol and the envelope from the service's model, and this
/// refusal is neither the protocol's status nor a modelled shape.
#[must_use]
pub fn refusal_response(message: &str) -> RtResponse {
    let body = ::serde_json::json!({
        "__type": AUTHORIZER_REFUSAL_CODE,
        AUTHORIZER_DETAIL_KEY: message,
    });
    let status = StatusCode::try_from(AUTHORIZER_REFUSAL_STATUS)
        .expect("the layer's refusal status is a constant");
    let mut response = RtResponse::new(status, SdkBody::from(body.to_string()));
    let headers = response.headers_mut();
    headers.insert("content-type", JSON_CONTENT_TYPE);
    headers.insert("x-amzn-errortype", AUTHORIZER_REFUSAL_CODE);
    response
}

/// How this endpoint words a refusal of a value the request carries OUTSIDE its body (an
/// `@httpLabel` path segment): the framework's own clause and envelope, with the offending
/// VALUE withheld.
///
/// RECORDED: the clause names the member and the requirement it failed — `Value at
/// '<member>' failed to satisfy constraint: <requirement>` inside AWS's
/// `N validation error(s) detected` envelope — and no part of it is read off the request.
/// Nothing about that sentence is restated here: the violations are the framework's own and
/// so is the rendering ([`envelope`]), which already has a withheld-value clause
/// ([`Violation::sensitive`], the flag its renderer reads to leave the value out), so this
/// wording selects that clause rather than writing a second one.
#[must_use]
pub fn request_line_refusal(refused: &[(Violation, SubmittedEcho)]) -> Option<Refused> {
    let withheld: Vec<Violation> = refused
        .iter()
        .map(|(violation, _)| Violation {
            value: None,
            sensitive: true,
            ..violation.clone()
        })
        .collect();
    Some(Refused {
        code: VALIDATION_EXCEPTION_CODE.to_string(),
        message: envelope(&withheld)?,
    })
}

/// How this endpoint words a refusal of a `@sensitive` member of the request's BODY: its ONE fixed request-validation sentence, naming neither the member nor the value.
///
/// RECORDED: the body of a call to this endpoint carries the clinical free text the model
/// marks `@sensitive` (`PatientInsightsEncounterContext$encounterReason`,
/// `PatientInsightsPatientContext`'s members, `UserContext$userId`,
/// `FHIRServer$oauthToken` — every one `@sensitive`,
/// `smithy_query(query="closure",operation="StartPatientInsightsJob")`), and a refusal
/// naming one of those discloses NOTHING about it: not the value, which the framework's walk
/// already withholds ([`Violation::sensitive`]), and not the member path either, which is the
/// one thing the standard clause would still state. The sentence is the one the handler
/// behind the door states for the member it judges itself
/// (`crate::state::output_location_within_shape`), stated once in
/// [`crate::service::error_detail::REQUEST_VALIDATION_FAILED_MESSAGE`].
///
/// A refusal that names a sensitive member AT ALL is collapsed whole, rather than only the
/// clause about that member: a clause naming the others would leave the sensitive member's
/// path in the body it is meant to keep out of. A refusal that names NONE of them is left to
/// the layers behind the door, which word it as they word every other request this service
/// refuses — nothing recorded says this endpoint states those differently.
#[must_use]
pub fn body_refusal(refused: &[(Violation, SubmittedEcho)]) -> Option<Refused> {
    refused
        .iter()
        .any(|(violation, _)| violation.sensitive)
        .then(|| Refused {
            code: VALIDATION_EXCEPTION_CODE.to_string(),
            message: super::error_detail::REQUEST_VALIDATION_FAILED_MESSAGE.to_string(),
        })
}

/// One operation of the patient-insights runtime endpoint, served behind that endpoint's
/// authorization layer.
///
/// Holds the shared engine, because resolving the domain a request addresses is a question
/// about this service's own store, and the operation it stands in front of — already wrapped
/// in the shared front door that carries the two wordings above.
pub struct DomainAuthorized<Eng, Inner> {
    engine: Arc<Eng>,
    /// The wrapped operation's own modelled input schema, which carries the `@http` URI
    /// pattern the `domainId` label's POSITION is read off — so the layer reads the label
    /// from the model rather than from a path it spells itself.
    input_schema: &'static Schema,
    /// Which sentence this operation's path words an unresolvable domain id with
    /// ([`UnresolvedDomain`]).
    unresolved: UnresolvedDomain,
    inner: Inner,
}

impl<Eng: Send + Sync + 'static, Inner: ErasedOperation> DomainAuthorized<Eng, Inner> {
    /// This layer's answer to `req`, or `None` when the domain it addresses is authorized
    /// and the request may reach the operation behind the door.
    ///
    /// Synchronous, and the store is locked and released inside it: nothing borrowed from
    /// the store is held across the await in [`ErasedOperation::run`].
    ///
    /// A store this layer cannot reach is not a statement about the request — the service
    /// was mounted on a foreign engine — so such a request is handed on, and the operation
    /// reports it through the server-side shape this service models for it
    /// (`crate::state::store_unreachable`).
    fn refusal(&self, req: &RtRequest, ctx: &OperationContext<'_>) -> Option<RtResponse> {
        let domain_id = label_value(self.input_schema, req.uri(), DOMAIN_ID_MEMBER)?;
        // The first question: is this a domain id at all? Asked without reading any state,
        // because the answer does not depend on any.
        if !within_domain_id_shape(&domain_id) {
            return Some(refusal_response(DOMAIN_NOT_VALID_MESSAGE));
        }
        // The second: does it resolve to a domain this account holds live in the Region the
        // request was signed for? A domain on its way out or already gone resolves to
        // nothing here.
        let state = crate::state::service_state(&*self.engine)?;
        let region = crate::state::region_of(ctx);
        let store = state.lock();
        if store.live_domain(&region, &domain_id).is_some() {
            return None;
        }
        // And the third, asked by the path that would write state under the domain and not
        // by the one that only reads from it: did this service ever allocate a domain under
        // that id at all? An id it did names a domain of this account that cannot be
        // reached now; an id it never did names no domain of this service, which is the
        // same answer as the value that is not a domain id above.
        let allocated = store.has_allocated_domain(&domain_id);
        Some(refusal_response(self.unresolved.sentence(allocated)))
    }
}

impl<Eng, Inner> ErasedOperation for DomainAuthorized<Eng, Inner>
where
    Eng: Send + Sync + 'static,
    Inner: ErasedOperation,
{
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            if let Some(refused) = self.refusal(req, ctx) {
                return refused;
            }
            self.inner.run(svc, req, ctx).await
        })
    }

    /// The wrapped operation's modelled auth schemes: standing a layer in front of an
    /// operation must not change which schemes sign it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        self.inner.auth_schemes()
    }
}

/// Serve `operation` behind the patient-insights runtime endpoint: its domain is authorized
/// first ([`DomainAuthorized`]), wording an id it resolves nothing for as `unresolved` says
/// this operation's path words it ([`UnresolvedDomain`]), and a refusal of the request's own
/// values is worded as that endpoint words it ([`request_line_refusal`], [`body_refusal`]).
///
/// Filed under the operation's own [`Operation::NAME`] — the model-derived routing key the
/// generated table is keyed by, read off the operation rather than spelled again — so a
/// wrapped operation cannot be filed under a key the protocol never resolves.
pub fn serve<Eng, O>(
    table: &mut OperationRoutingTable,
    engine: Arc<Eng>,
    operation: O,
    unresolved: UnresolvedDomain,
) where
    Eng: Send + Sync + 'static,
    O: Operation + ErasedOperation + 'static,
{
    let door = FrontDoor::worded(operation, body_refusal).wording_uri(request_line_refusal);
    table.add_operation(
        O::NAME,
        Box::new(DomainAuthorized {
            engine,
            input_schema: O::INPUT_SCHEMA,
            unresolved,
            inner: door,
        }) as Box<dyn ErasedOperation>,
    );
}

/// The value `uri` carries for the `@httpLabel` member `member`, read off `input_schema`'s
/// own `@http` URI pattern: the position of the `{member}` placeholder in the pattern is the
/// position of the value in the request's path.
///
/// `None` when the operation binds no such label, or when the request's path is shorter than
/// the pattern — neither of which this layer has anything to say about, so such a request is
/// handed to the operation and answered by the routing and boundary layers that own it.
///
/// The path is taken through the shared readers ([`::service_common::request_path`] for the
/// absolute-form target an SDK may send, [`::service_common::nth_path_segment`] and
/// [`::service_common::percent_decode_path_label`] for the segment itself), so the label
/// reads here exactly as the codec behind the door reads it.
fn label_value(input_schema: &Schema, uri: &str, member: &str) -> Option<String> {
    let binding = input_schema.http()?;
    let pattern = binding.uri();
    let placeholder = format!("{{{member}}}");
    let index = pattern
        .split('?')
        .next()
        .unwrap_or(pattern)
        .trim_matches('/')
        .split('/')
        .position(|segment| segment == placeholder)?;
    ::service_common::nth_path_segment(::service_common::request_path(uri), index)
        .map(::service_common::percent_decode_path_label)
}

#[cfg(test)]
mod tests {
    use super::*;

    use ::smithy_server_runtime::ViolationKind;

    /// The two operations this endpoint serves, with the schema whose URI pattern carries
    /// the domain label.
    fn served() -> Vec<(&'static str, &'static Schema)> {
        vec![
            (
                "GetPatientInsightsJob",
                crate::ops::types::GET_PATIENT_INSIGHTS_JOB_INPUT_SCHEMA,
            ),
            (
                "StartPatientInsightsJob",
                crate::state::START_PATIENT_INSIGHTS_JOB_INPUT_SCHEMA,
            ),
        ]
    }

    /// RULE: the domain label is read from the position the operation's own modelled URI
    /// pattern gives it, whatever the request's form.
    #[test]
    fn the_domain_label_is_read_from_the_modelled_uri_pattern() {
        let id = "dom-0123456789abcdef0123";
        for (operation, schema) in served() {
            let pattern = schema
                .http()
                .unwrap_or_else(|| panic!("case {operation:?}: the model binds an @http uri"))
                .uri()
                .to_string();
            // The modelled pattern with its one label filled in, which is the path a client
            // sends — plus the forms a request may arrive in: a query string, an
            // absolute-form target, and a percent-encoded label.
            let path = pattern.replace("{domainId}", id).replace("{jobId}", "job-0");
            let rows: Vec<(&str, String, Option<&str>)> = vec![
                ("the modelled path", path.clone(), Some(id)),
                (
                    "a query string after the path",
                    format!("{path}?probe=1"),
                    Some(id),
                ),
                (
                    "an absolute-form target",
                    format!("https://runtime.localhost:9297{path}"),
                    Some(id),
                ),
                (
                    "a percent-encoded label",
                    path.replace(id, &id.replace('-', "%2D")),
                    Some(id),
                ),
                (
                    "a path shorter than the pattern",
                    "/domain".to_string(),
                    None,
                ),
            ];
            for (case, uri, expected) in &rows {
                let read = label_value(schema, uri, DOMAIN_ID_MEMBER);
                assert_eq!(
                    read.as_deref(),
                    *expected,
                    "case {operation:?} / {case:?} ({uri}): expected {expected:?}, got {read:?}"
                );
            }
        }
    }

    /// RULE: a value is a domain id when it is inside `DomainId`'s own `@length` and matches
    /// its own `@pattern` — the rows sit at each published bound and one past each, and span
    /// both modelled prefixes and the characters the class admits and excludes.
    #[test]
    fn a_domain_id_is_judged_by_the_shape_the_model_declares() {
        let rows: Vec<(&str, String, bool)> = vec![
            ("the shortest modelled length", format!("dom-{}", "a".repeat(16)), true),
            ("the longest modelled length", format!("dom-{}", "z".repeat(21)), true),
            ("the other modelled prefix", format!("hai-{}", "0".repeat(17)), true),
            ("digits throughout", format!("dom-{}", "9".repeat(18)), true),
            (
                "one character below the shortest modelled length",
                format!("dom-{}", "a".repeat(15)),
                false,
            ),
            (
                "one character above the longest modelled length",
                format!("hai-{}", "b".repeat(22)),
                false,
            ),
            ("a foreign prefix inside the length", format!("res-{}", "0".repeat(17)), false),
            ("uppercase, outside the class", format!("dom-{}", "A".repeat(18)), false),
            ("a separator outside the class", format!("hai-{}_{}", "c".repeat(8), "9".repeat(8)), false),
            ("the prefix alone, padded by nothing", "dom-".to_string(), false),
            ("empty", String::new(), false),
            (
                // The length is counted in CHARACTERS, so a multi-byte value inside the
                // bound is still outside the pattern's class.
                "multi-byte characters inside the length",
                format!("dom-{}", "é".repeat(16)),
                false,
            ),
        ];
        for (case, value, expected) in &rows {
            let within = within_domain_id_shape(value);
            assert_eq!(
                within, *expected,
                "case {case:?} ({value}): expected within={expected}, got {within}"
            );
        }
    }

    /// RULE: which sentence an id inside `DomainId`'s shape that resolves to nothing earns is
    /// the PATH's question — the read path answers account-scoped for every such id, while
    /// the path that would write state under the domain answers account-scoped only for an id
    /// this service really allocated a domain under, and otherwise answers as it does for a
    /// value that is no domain id at all.
    #[test]
    fn an_unresolvable_domain_id_takes_the_sentence_its_path_states() {
        for (case, path, allocated, expected) in [
            (
                "the read path, an id never allocated",
                UnresolvedDomain::AccountScoped,
                false,
                DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
            ),
            (
                "the read path, an id allocated and no longer resolving",
                UnresolvedDomain::AccountScoped,
                true,
                DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
            ),
            (
                "the start path, an id never allocated",
                UnresolvedDomain::AllocationScoped,
                false,
                DOMAIN_NOT_VALID_MESSAGE,
            ),
            (
                "the start path, an id allocated and no longer resolving",
                UnresolvedDomain::AllocationScoped,
                true,
                DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
            ),
        ] {
            let stated = path.sentence(allocated);
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }

    /// RULE: the layer's refusal is its own status, code, key and fixed sentence — nothing
    /// read off the request appears in it, and each question the layer asks has its own
    /// sentence.
    #[test]
    fn the_layers_refusal_states_its_own_status_code_and_sentence() {
        for (case, message) in [
            ("a value that is not a domain id", DOMAIN_NOT_VALID_MESSAGE),
            (
                "a domain id that resolves to nothing",
                DOMAIN_NOT_FOUND_FOR_ACCOUNT_MESSAGE,
            ),
        ] {
            let answered = refusal_response(message);
            assert_eq!(
                answered.status().as_u16(),
                AUTHORIZER_REFUSAL_STATUS,
                "case {case:?}: expected HTTP {AUTHORIZER_REFUSAL_STATUS}, got {}",
                answered.status()
            );
            assert_eq!(
                answered.headers().get("x-amzn-errortype"),
                Some(AUTHORIZER_REFUSAL_CODE),
                "case {case:?}: expected the code in the header a client resolves it from"
            );
            let body: ::serde_json::Value = ::serde_json::from_slice(
                answered.body().bytes().expect("an in-memory body"),
            )
            .unwrap_or_else(|error| panic!("case {case:?}: a JSON body ({error})"));
            assert_eq!(
                body[AUTHORIZER_DETAIL_KEY].as_str(),
                Some(message),
                "case {case:?}: expected the sentence under {AUTHORIZER_DETAIL_KEY:?}, got {body}"
            );
            assert_eq!(
                body["__type"].as_str(),
                Some(AUTHORIZER_REFUSAL_CODE),
                "case {case:?}: expected the body to name the code, got {body}"
            );
        }
    }

    /// RULE: a refusal of a value bound to the request URI names the member and the
    /// requirement it failed, and NEVER the value — whichever constraint it failed, and
    /// however many violations one request carries.
    #[test]
    fn a_request_line_refusal_names_the_member_and_withholds_the_value() {
        let value = "sim2real-probe-job-000000000000000000";
        let rows: Vec<(&str, Vec<Violation>, &str)> = vec![
            (
                "one value past a modelled maximum",
                vec![Violation {
                    path: "jobId".to_string(),
                    kind: ViolationKind::MaxLength(36),
                    value: Some(value.to_string()),
                    sensitive: false,
                }],
                "1 validation error detected: Value at 'jobId' failed to satisfy constraint: \
                 Member must have length less than or equal to 36",
            ),
            (
                "one value short of a modelled minimum",
                vec![Violation {
                    path: "jobId".to_string(),
                    kind: ViolationKind::MinLength(1),
                    value: Some(String::new()),
                    sensitive: false,
                }],
                "1 validation error detected: Value at 'jobId' failed to satisfy constraint: \
                 Member must have length greater than or equal to 1",
            ),
            (
                "two violations of one request",
                vec![
                    Violation {
                        path: "jobId".to_string(),
                        kind: ViolationKind::MaxLength(36),
                        value: Some(value.to_string()),
                        sensitive: false,
                    },
                    Violation {
                        path: "domainId".to_string(),
                        kind: ViolationKind::Pattern(DOMAIN_ID_PATTERN.to_string()),
                        value: Some("res-0a1b2c3d4e5f6a7b8c9d".to_string()),
                        sensitive: false,
                    },
                ],
                "2 validation errors detected: Value at 'jobId' failed to satisfy constraint: \
                 Member must have length less than or equal to 36; Value at 'domainId' failed \
                 to satisfy constraint: Member must satisfy regular expression pattern: \
                 ^(hai-|dom-)[a-z0-9]+$",
            ),
        ];
        for (case, violations, expected) in &rows {
            let refused: Vec<(Violation, SubmittedEcho)> = violations
                .iter()
                .map(|violation| {
                    (
                        violation.clone(),
                        SubmittedEcho::Rendered(
                            violation.value.clone().unwrap_or_default(),
                        ),
                    )
                })
                .collect();
            let stated = request_line_refusal(&refused)
                .unwrap_or_else(|| panic!("case {case:?}: expected a stated refusal"));
            assert_eq!(
                stated.code, VALIDATION_EXCEPTION_CODE,
                "case {case:?}: expected the modelled client-input code, got {:?}",
                stated.code
            );
            assert_eq!(
                stated.message, *expected,
                "case {case:?}: expected {expected:?}, got {:?}",
                stated.message
            );
            assert!(
                !stated.message.contains(value),
                "case {case:?}: the value must be withheld, got {:?}",
                stated.message
            );
        }
        assert!(
            request_line_refusal(&[]).is_none(),
            "case \"no violation at all\": expected nothing to state"
        );
    }

    /// RULE: a refusal naming a `@sensitive` member of the body is the one fixed sentence,
    /// whichever constraint that member failed and whatever else the body broke — and a
    /// refusal naming none of them is left to the layers behind the door.
    #[test]
    fn a_body_refusal_naming_a_sensitive_member_is_one_fixed_sentence() {
        let sensitive = |path: &str, kind: ViolationKind| Violation {
            path: path.to_string(),
            kind,
            value: None,
            sensitive: true,
        };
        let plain = |path: &str, kind: ViolationKind, value: Option<&str>| Violation {
            path: path.to_string(),
            kind,
            value: value.map(str::to_string),
            sensitive: false,
        };
        // One row per way a refusal can name a member whose shape is `@sensitive`: the
        // clinical free text past its modelled maximum and short of its minimum, another
        // sensitive member of the same body, and a body that breaks a sensitive rule
        // alongside a plain one.
        let collapsed: Vec<(&str, Vec<Violation>)> = vec![
            (
                "the clinical free text past its modelled maximum",
                vec![sensitive(
                    "encounterContext.encounterReason",
                    ViolationKind::MaxLength(256),
                )],
            ),
            (
                "the clinical free text short of its modelled minimum",
                vec![sensitive(
                    "encounterContext.encounterReason",
                    ViolationKind::MinLength(1),
                )],
            ),
            (
                "another sensitive member of the same body",
                vec![sensitive(
                    "patientContext.dateOfBirth",
                    ViolationKind::Pattern("^\\d{4}".to_string()),
                )],
            ),
            (
                "a sensitive member alongside a plain one",
                vec![
                    sensitive(
                        "encounterContext.encounterReason",
                        ViolationKind::MaxLength(256),
                    ),
                    plain(
                        "inputDataConfig",
                        ViolationKind::MissingRequiredMember,
                        None,
                    ),
                ],
            ),
        ];
        for (case, violations) in &collapsed {
            let refused: Vec<(Violation, SubmittedEcho)> = violations
                .iter()
                .map(|violation| (violation.clone(), SubmittedEcho::Absent))
                .collect();
            let stated = body_refusal(&refused)
                .unwrap_or_else(|| panic!("case {case:?}: expected a stated refusal"));
            assert_eq!(
                (stated.code.as_str(), stated.message.as_str()),
                (
                    VALIDATION_EXCEPTION_CODE,
                    super::super::error_detail::REQUEST_VALIDATION_FAILED_MESSAGE
                ),
                "case {case:?}: expected the endpoint's one fixed sentence, got {stated:?}"
            );
            for violation in violations {
                assert!(
                    !stated.message.contains(&violation.path),
                    "case {case:?}: the member path must not be disclosed, got {:?}",
                    stated.message
                );
            }
        }

        // And the other side: a refusal that names no sensitive member is not this
        // endpoint's to word.
        let left_alone: Vec<(&str, Vec<Violation>)> = vec![
            (
                "a plain member outside its modelled pattern",
                vec![plain(
                    "outputDataConfig.s3OutputPath",
                    ViolationKind::Pattern("^s3://".to_string()),
                    Some("not-an-s3-uri"),
                )],
            ),
            (
                "a required member the request left out",
                vec![plain(
                    "inputDataConfig",
                    ViolationKind::MissingRequiredMember,
                    None,
                )],
            ),
            ("a body that broke nothing", Vec::new()),
        ];
        for (case, violations) in &left_alone {
            let refused: Vec<(Violation, SubmittedEcho)> = violations
                .iter()
                .map(|violation| (violation.clone(), SubmittedEcho::Absent))
                .collect();
            let stated = body_refusal(&refused);
            assert!(
                stated.is_none(),
                "case {case:?}: expected the layers behind the door to word it, got {stated:?}"
            );
        }
    }
}
