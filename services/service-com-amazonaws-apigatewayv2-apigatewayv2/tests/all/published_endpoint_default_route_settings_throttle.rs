// SPDX-License-Identifier: CC0-1.0

//! What a stage's `DefaultRouteSettings` throttle decides for a burst made at the address an
//! HTTP api PUBLISHES, over a real connection to that address.
//!
//! The rule, one level above the recorded case (an api whose `$default` stage states
//! `DefaultRouteSettings` of one request a second with a burst of one, invoked at the value
//! `CreateApi` announced):
//!
//! > The value `Api$ApiEndpoint` carries is an address a client DIALS — "the URI of the API …
//! > The stage name is typically appended to this URI to form a complete path to a deployed API
//! > stage" — so it names an address THIS emulator answers on, and a request a client builds
//! > from it is answered from the api's own records: a stage's `DefaultRouteSettings` meter
//! > EVERY route of that stage, so the burst they state is admitted to the route's integration
//! > and the excess is shed by the gateway itself with `429` `{"message":"Too Many Requests"}`
//! > — framed as JSON, decided before the integration is reached, and lifted again as the rate
//! > they state refills the bucket.
//!
//! Why this suite exists beside the others: `published_invoke_socket_front_door` drives the
//! throttle at this address through a stage's `RouteSettings` OVERRIDE, with its
//! `DefaultRouteSettings` as the generous twin that sheds nothing, and
//! `http_api_published_endpoint_throttled_stage` drives the stage's DEFAULTS in process, at this
//! emulator's front door rather than at the socket the control plane published. Neither sheds a
//! request metered by the stage's own defaults AT the published address, over a connection a
//! client opened to it, which is what the recorded case does — and a published address nothing
//! answers on produces no status at all, so an answer of either kind arriving is itself what
//! says the address is real.
//!
//! The rows span what the rule generalises over: the stage the api is deployed to (the reserved
//! stage that serves the api's root, and a named one), the form the client builds the invoke URL
//! in (the published value on its own, and the serving stage's name appended to it), the route
//! key and the path within the stage that matches it (the api's root, a named path, a greedy
//! proxy route), the burst the settings state (one, and wider), the Region the control-plane
//! call was signed for, and the rate they state. The recorded case is ONE row.
//!
//! Nothing here asserts on elapsed time. A row whose rate refills one request's capacity in
//! minutes ([`REFILLS_NOTHING_HERE`]) cannot have repaid what the case drew while the case runs,
//! so every request beyond its burst is shed however slowly the host runs it; the row that
//! states the recorded rate repays one request a second, so only one of them is held to the
//! refusal ([`AT_LEAST_ONE`]) and the recovery leg LOOKS AGAIN until the bucket has refilled
//! rather than waiting for a fixed time.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::{EndpointUrl, MultiServiceRouter};

use crate::api_lifecycle::{as_str, call_at_host, emulator};
use crate::published_invoke_socket_front_door::{announced_parts, request, Answered};

/// The endpoint this emulator is taken to be served at, which is what makes it publish a
/// dialable address for an api's data plane at all — a well-formed authority nothing dials: the
/// socket the api is published on binds a loopback port of its own.
const SERVED_AT: &str = "https://127.0.0.1:9297";

/// The `Host` every control-plane call below carries: this emulator's own endpoint, which is
/// what a client configured with one local endpoint URL sends.
const CONTROL_PLANE_HOST: &str = "127.0.0.1:9297";

/// The status an `HTTP_PROXY` route answers a request its throttle ADMITTED with: this emulator
/// serves nothing at the upstream the integration names, so the caller is sent there — `307`,
/// carrying that `IntegrationUri`. Reaching it is what says the request resolved all the way to
/// the route's integration.
const SERVED: u16 = 307;

/// The upstream every row's `HTTP_PROXY` integration fronts.
const UPSTREAM: &str = "https://upstream.example.com/orders";

/// The status and the sentence the gateway answers a request the serving stage's route settings
/// SHED with, and the media type that body is framed as.
const THROTTLED: u16 = 429;
const THROTTLED_MESSAGE: &str = "Too Many Requests";
const JSON: &str = "application/json";

/// The reserved stage "that serves an api's root" (`$default`), reached with no stage segment in
/// the path at all as well as with its name spelled out.
const DEFAULT_STAGE: &str = "$default";

/// A `ThrottlingRateLimit` written in fractions of a request a second: it refills one request's
/// capacity in minutes, so a row metered at it has repaid nothing a case drew by the time that
/// case ends however slowly the host runs it, and what such a row sheds is the stage's settings
/// rather than the clock.
const REFILLS_NOTHING_HERE: f64 = 0.01;

/// The rate the recorded case states: one request a second, which refills a request's capacity
/// while the case runs.
const RECORDED_RATE: f64 = 1.0;

/// How many requests each case sends beyond the burst its settings state, so every row covers
/// both outcomes: the burst is admitted and what follows it meets a spent bucket.
const BEYOND_THE_BURST: usize = 2;

/// How many of the requests beyond the burst a row whose rate COULD refill while the case runs
/// is held to the refusal: one of them, which leaves the clock room to have repaid the others
/// whatever the host was doing.
const AT_LEAST_ONE: usize = 1;

/// How long the recovery leg keeps looking for the metered route to serve again, and how long
/// between two looks. Generous on purpose, so a loaded host never decides the outcome: the row
/// that runs it states a rate that repays a request a second.
const REFILL_BUDGET: Duration = Duration::from_secs(60);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// One row: the Region the control-plane calls are signed for, what is deployed, how the
/// stage's `DefaultRouteSettings` meter it, and how the client composes the invoke URL.
struct Row {
    case: &'static str,
    region: &'static str,
    stage_name: &'static str,
    route_key: &'static str,
    /// The path within the stage that matches that route key.
    route_path: &'static str,
    /// `ThrottlingRateLimit` and `ThrottlingBurstLimit`, as the stage's `DefaultRouteSettings`
    /// state them.
    rate: f64,
    burst: i32,
    /// Whether the client appends the serving stage's name to the published value — both
    /// spellings `Api$ApiEndpoint` carries in one word ("the stage name is TYPICALLY appended to
    /// this URI"): the stage that serves the api's root is reached with no stage segment at all,
    /// and any stage with its name as the first segment.
    stage_appended: bool,
}

impl Row {
    /// How many of the requests beyond the burst are held to the gateway's own refusal.
    fn shed_beyond_the_burst(&self) -> usize {
        if self.rate <= REFILLS_NOTHING_HERE {
            BEYOND_THE_BURST
        } else {
            AT_LEAST_ONE
        }
    }

    /// How many requests the bucket admits before it is spent: the capacity the defaults hold
    /// — the burst they state, or what their rate refills over the span the rate is held over
    /// ([`::service_common::token_bucket::RATE_HELD_OVER`]) where that is wider, since what the
    /// pair asks the gateway to shed is the excess of what arrives faster than the rate.
    fn burst_admits(&self) -> usize {
        let held = f64::from(self.burst)
            .max(self.rate * ::service_common::token_bucket::RATE_HELD_OVER.as_secs_f64());
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let admits = held.floor() as usize;
        admits
    }

    /// Whether this row's rate repays a request's capacity while the case runs, which is what
    /// makes the recovery leg observable at all.
    fn refills_while_the_case_runs(&self) -> bool {
        self.rate > REFILLS_NOTHING_HERE
    }

    /// The request path a client builds from the published value's `base` path.
    fn path(&self, base: &str) -> String {
        if self.stage_appended {
            format!("{base}/{}{}", self.stage_name, self.route_path)
        } else {
            format!("{base}{}", self.route_path)
        }
    }

    /// What a failing assertion calls the form the invoke URL was built in.
    fn form(&self) -> &'static str {
        if self.stage_appended {
            "the published endpoint with the serving stage appended"
        } else {
            "the published endpoint on its own"
        }
    }
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the recorded case: the root route of a $default stage whose defaults state \
                   one request a second with a burst of one, invoked at the published value \
                   itself",
            region: "us-west-2",
            stage_name: DEFAULT_STAGE,
            route_key: "GET /",
            route_path: "/",
            rate: RECORDED_RATE,
            burst: 1,
            stage_appended: false,
        },
        Row {
            case: "a named path on the $default stage, invoked at the published value itself",
            region: "eu-west-1",
            stage_name: DEFAULT_STAGE,
            route_key: "GET /orders",
            route_path: "/orders",
            rate: REFILLS_NOTHING_HERE,
            burst: 1,
            stage_appended: false,
        },
        Row {
            case: "a greedy proxy route on a NAMED stage with a burst wider than one, invoked \
                   with the stage name appended",
            region: "ap-southeast-2",
            stage_name: "prod",
            route_key: "ANY /{proxy+}",
            route_path: "/orders/latest",
            rate: REFILLS_NOTHING_HERE,
            burst: 3,
            stage_appended: true,
        },
        Row {
            case: "a greedy proxy route on the $default stage, invoked with that stage's own \
                   name appended",
            region: "eu-north-1",
            stage_name: DEFAULT_STAGE,
            route_key: "ANY /{proxy+}",
            route_path: "/items/42",
            rate: REFILLS_NOTHING_HERE,
            burst: 2,
            stage_appended: true,
        },
    ]
}

/// RULE: a burst a client makes at the address an HTTP api published is answered from that api's
/// records — the stage's `DefaultRouteSettings` admit their burst to the route's integration and
/// shed the excess with `429` `{"message":"Too Many Requests"}`, framed as JSON and decided
/// before the integration is reached — and the metered route serves again as their rate refills
/// the bucket.
#[tokio::test]
async fn the_published_address_sheds_what_the_stages_default_route_settings_meter() {
    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        // One emulator per row, so each row meets a stage whose bucket is full.
        let mut emulator = emulator();
        emulator.set_url_base(
            EndpointUrl::parse(SERVED_AT).expect("a base URL this emulator can be served at"),
        );
        let name = format!("default-throttled-{index}");
        let (api_id, announced) = deploy(&emulator, &row, &name).await;
        // The value a client was handed is an address THIS emulator answers on: the address the
        // socket serving the plane landed on, with the api behind the reserved data-plane path.
        let (authority, base) = announced_parts(case, &api_id, &announced);
        let path = row.path(&base);
        let form = row.form();

        let mut answers = Vec::new();
        for _ in 0..(row.burst_admits() + BEYOND_THE_BURST) {
            answers.push(request(case, &authority, "GET", &path, &authority, &[]).await);
        }

        // Whatever each request was answered, it was answered BY THE API: the published address
        // is one this emulator serves, so no answer of the two the stage's settings produce is
        // missing and nothing else appears.
        for (sent, answered) in answers.iter().enumerate() {
            assert!(
                answered.status == SERVED || answered.status == THROTTLED,
                "case {case:?}: request {sent} to {form} ({authority}{path}) must be answered by \
                 the route's integration ({SERVED}) or shed by the stage's defaults \
                 ({THROTTLED}), got {answered:?}"
            );
        }

        // The burst the defaults state is admitted, and an admitted request is the
        // INTEGRATION's answer: the route the published address resolved to was reached.
        for (sent, answered) in answers.iter().take(row.burst_admits()).enumerate() {
            assert_eq!(
                answered.status, SERVED,
                "case {case:?}: request {sent} of the burst to {form} ({authority}{path}) must \
                 be admitted, got {answered:?}"
            );
            assert_eq!(
                answered.field("location"),
                Some(UPSTREAM),
                "case {case:?}: request {sent} to {form} must be sent to the upstream the \
                 integration names, got {answered:?}"
            );
        }

        // And the requests beyond it meet the gateway's OWN refusal, in the envelope a shed
        // request carries, with the integration not reached for them.
        let beyond: Vec<&Answered> = answers.iter().skip(row.burst_admits()).collect();
        let statuses: Vec<u16> = beyond.iter().map(|answered| answered.status).collect();
        let shed: Vec<&&Answered> = beyond
            .iter()
            .filter(|answered| answered.status == THROTTLED)
            .collect();
        assert!(
            shed.len() >= row.shed_beyond_the_burst(),
            "case {case:?}: expected at least {} of the {} requests beyond the burst to {form} \
             ({authority}{path}) shed by the stage's defaults, got {statuses:?}",
            row.shed_beyond_the_burst(),
            beyond.len()
        );
        for answered in shed {
            assert_shed(case, form, answered);
        }

        // The refusal is the throttle's and not the address's: a route the settings meter is
        // served again once their rate has refilled the bucket.
        if row.refills_while_the_case_runs() {
            let answered = serves_again(case, form, &authority, &path).await;
            assert_eq!(
                answered.field("location"),
                Some(UPSTREAM),
                "case {case:?}: the refilled route must reach the upstream the integration \
                 names, got {answered:?}"
            );
        }
    }
}

/// Assert `answered` is the gateway's own refusal of a shed request: the status, the exact
/// sentence, the media type the body is framed as, and no sign of the integration having been
/// reached.
fn assert_shed(case: &str, form: &str, answered: &Answered) {
    assert_eq!(
        (answered.status, answered.message().as_str()),
        (THROTTLED, THROTTLED_MESSAGE),
        "case {case:?}: a shed request to {form} must be {THROTTLED} \
         {THROTTLED_MESSAGE:?}, got {answered:?}"
    );
    assert_eq!(
        answered.json(),
        json!({ "message": THROTTLED_MESSAGE }),
        "case {case:?}: a shed request to {form} must carry the throttling body and nothing \
         else, got {answered:?}"
    );
    assert_eq!(
        answered.field("content-type"),
        Some(JSON),
        "case {case:?}: a shed request to {form} must be framed as {JSON}, got {answered:?}"
    );
    assert_eq!(
        answered.field("location"),
        None,
        "case {case:?}: a shed request to {form} must not reach the route's integration, got \
         {answered:?}"
    );
}

/// Look again at the metered route until the rate its stage states has refilled the bucket and
/// the route is served, and answer that answer.
///
/// The condition is what is waited for, never a span of time: until the route serves, every
/// answer must still be the throttle's own refusal, and the budget is a generous bound on the
/// looking rather than a measurement of it.
async fn serves_again(case: &str, form: &str, authority: &str, path: &str) -> Answered {
    let deadline = Instant::now() + REFILL_BUDGET;
    loop {
        let answered = request(case, authority, "GET", path, authority, &[]).await;
        if answered.status == SERVED {
            return answered;
        }
        assert_shed(case, form, &answered);
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the route {form} ({authority}{path}) meters was never served again \
             as its rate refilled the bucket, last answer {answered:?}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// Deploy the row's api: an `HTTP_PROXY` integration, the route that fronts it, and an
/// auto-deploying stage whose `DefaultRouteSettings` state the row's rate-and-burst pair.
/// Answers the `ApiId` and the `ApiEndpoint` `CreateApi` announced.
async fn deploy(emulator: &MultiServiceRouter, row: &Row, name: &str) -> (String, String) {
    let case = row.case;
    let call = |method: &'static str, uri: String, body: Option<Value>| async move {
        call_at_host(emulator, CONTROL_PLANE_HOST, row.region, method, &uri, body).await
    };

    let (status, api) = call(
        "POST",
        "/v2/apis".to_string(),
        Some(json!({ "name": name, "protocolType": "HTTP" })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateApi must answer 201, got {status} {api}"
    );
    let api_id = as_str(&api, "apiId");
    let announced = as_str(&api, "apiEndpoint");

    let (status, integration) = call(
        "POST",
        format!("/v2/apis/{api_id}/integrations"),
        Some(json!({
            "integrationType": "HTTP_PROXY",
            "integrationMethod": "GET",
            "integrationUri": UPSTREAM,
            "payloadFormatVersion": "1.0"
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateIntegration must answer 201, got {status} {integration}"
    );
    let integration_id = as_str(&integration, "integrationId");

    let (status, route) = call(
        "POST",
        format!("/v2/apis/{api_id}/routes"),
        Some(json!({
            "routeKey": row.route_key,
            "target": format!("integrations/{integration_id}")
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateRoute must answer 201, got {status} {route}"
    );

    let (status, created) = call(
        "POST",
        format!("/v2/apis/{api_id}/stages"),
        Some(json!({
            "stageName": row.stage_name,
            "autoDeploy": true,
            "defaultRouteSettings": {
                "throttlingRateLimit": row.rate,
                "throttlingBurstLimit": row.burst
            }
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: CreateStage must answer 201, got {status} {created}"
    );
    // The settings the throttle is metered by are the stage's own records, read back through the
    // operation that reports them, so a row is driven against settings the api really holds.
    let (status, stage) = call(
        "GET",
        format!("/v2/apis/{api_id}/stages/{}", row.stage_name),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetStage must answer 200, got {status} {stage}"
    );
    assert_eq!(
        stage.pointer("/defaultRouteSettings/throttlingBurstLimit"),
        Some(&json!(row.burst)),
        "case {case:?}: GetStage must report the burst the stage's defaults state, got {stage}"
    );

    (api_id, announced)
}
