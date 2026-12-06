// SPDX-License-Identifier: CC0-1.0

//! The harness every suite in this target shares: one service mounted on one shared
//! engine, reached over the wire.
//!
//! A test drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so a
//! response that is not computed from the shared store cannot pass. Keeping that walk
//! here means a suite holds only the rules it is about.

use std::sync::Arc;

use serde_json::Value;

use service_com_amazonaws_cloudwatchlogs_logs_20140328::ops::types::{Anomaly, LogEvent};
use service_com_amazonaws_cloudwatchlogs_logs_20140328::state::{
    ComAmazonawsCloudwatchlogsLogs20140328State, ANOMALY_DETECTOR_ANALYSIS_DELAY_MS,
    ANOMALY_DETECTOR_STATUS_ANALYZING, ANOMALY_DETECTOR_STATUS_TRAINING, ANOMALY_STATE_ACTIVE,
    EXPORT_TASK_COMPLETION_DELAY_MS, EXPORT_TASK_RUNNING_DELAY_MS,
    LOG_GROUP_METERING_INTERVAL_MS,
};

/// The region the tests' SigV4 credential scope names, so an ARN built from the request
/// is distinguishable from one built from a hardcoded default.
pub const REGION: &str = "eu-west-2";

/// One service mounted on one shared engine, reached over the wire.
pub struct Logs {
    router: smithy_server_runtime::MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Logs {
    pub fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = smithy_server_runtime::MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        Self { router, engine }
    }

    /// The ONE shared engine this service is mounted on — the store every request through
    /// [`Logs::call`] reads and writes.
    ///
    /// A suite reaches for this only to stand up a resource whose CREATING operation is
    /// still a scaffold stub, so there is no wire call that can put one in the store;
    /// everything it then asserts goes over the wire like any client's call.
    pub fn engine(&self) -> &Arc<engine::InMemoryEngine> {
        &self.engine
    }

    /// Call one operation, returning its HTTP status and parsed JSON body.
    pub async fn call(&self, operation: &str, body: &Value) -> (u16, Value) {
        self.call_in_region(REGION, operation, body).await
    }

    /// Call one operation with the SigV4 credential scope naming `region`, for a rule that is
    /// about which Region a request was made in rather than about its body.
    pub async fn call_in_region(
        &self,
        region: &str,
        operation: &str,
        body: &Value,
    ) -> (u16, Value) {
        let (status, _headers, payload) = self.call_raw_in_region(region, operation, body).await;
        let parsed = if payload.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&payload).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// One RAW exchange: the status, the response headers and the body bytes exactly as the
    /// service answered them.
    ///
    /// Every other call here reads the body as JSON. One operation's answer is not JSON —
    /// `StartLiveTail` serves `application/vnd.amazon.eventstream` frames — so its suite
    /// reads the bytes and the content type through this.
    pub async fn call_raw(
        &self,
        operation: &str,
        body: &Value,
    ) -> (u16, http::HeaderMap, bytes::Bytes) {
        self.call_raw_in_region(REGION, operation, body).await
    }

    /// [`Logs::call_raw`], with the credential scope naming `region`.
    pub async fn call_raw_in_region(
        &self,
        region: &str,
        operation: &str,
        body: &Value,
    ) -> (u16, http::HeaderMap, bytes::Bytes) {
        let request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("Logs_20140328.{operation}"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/logs/aws4_request, \
                     SignedHeaders=host;x-amz-target, Signature=0123456789abcdef"
                ),
            )
            .body(bytes::Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a valid request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        (status, headers, response.into_body())
    }

    /// Call one operation that must succeed, returning its response body.
    pub async fn ok(&self, operation: &str, body: &Value) -> Value {
        self.ok_in_region(REGION, operation, body).await
    }

    /// [`Logs::ok`], with the credential scope naming `region`.
    pub async fn ok_in_region(&self, region: &str, operation: &str, body: &Value) -> Value {
        let (status, parsed) = self.call_in_region(region, operation, body).await;
        assert_eq!(
            status, 200,
            "{operation} {body} in {region}: expected HTTP 200, got {status} {parsed}"
        );
        parsed
    }

    /// Call one operation that must be refused as a client error, returning its wire
    /// error code.
    pub async fn err(&self, operation: &str, body: &Value) -> String {
        self.err_in_region(REGION, operation, body).await
    }

    /// [`Logs::err`], with the credential scope naming `region`.
    pub async fn err_in_region(&self, region: &str, operation: &str, body: &Value) -> String {
        let (status, parsed) = self.call_in_region(region, operation, body).await;
        assert_eq!(
            status, 400,
            "{operation} {body} in {region}: expected HTTP 400, got {status} {parsed}"
        );
        error_code(&parsed)
    }

    /// Call one operation that must be refused as a client error, returning its wire
    /// error code AND the message it reports — for a refusal whose message the service
    /// builds from the request, so the message carries the rule.
    pub async fn refusal(&self, operation: &str, body: &Value) -> (String, String) {
        self.refusal_in_region(REGION, operation, body).await
    }

    /// [`Logs::refusal`], with the credential scope naming `region`.
    pub async fn refusal_in_region(
        &self,
        region: &str,
        operation: &str,
        body: &Value,
    ) -> (String, String) {
        let (status, parsed) = self.call_in_region(region, operation, body).await;
        assert_eq!(
            status, 400,
            "{operation} {body} in {region}: expected HTTP 400, got {status} {parsed}"
        );
        let message = parsed
            .get("message")
            .or_else(|| parsed.get("Message"))
            .and_then(Value::as_str)
            .unwrap_or_else(|| {
                panic!("{operation} {body}: a refusal carries a message, got {parsed}")
            })
            .to_string();
        (error_code(&parsed), message)
    }

    /// The one log group the service reports under `identifier` (a name or either ARN
    /// form), or `None` once it is gone. Every suite that reads a log group's state back
    /// goes through this, so what it asserts is what a client can observe.
    pub async fn describe_group(&self, identifier: &str) -> Option<Value> {
        let page = self
            .ok(
                "DescribeLogGroups",
                &serde_json::json!({"logGroupIdentifiers": [identifier]}),
            )
            .await;
        let groups = page
            .get("logGroups")
            .and_then(Value::as_array)
            .unwrap_or_else(|| panic!("DescribeLogGroups must return logGroups, got {page}"))
            .clone();
        assert!(
            groups.len() <= 1,
            "case {identifier}: at most one log group is reported under one identifier, got {groups:?}"
        );
        groups.into_iter().next()
    }

    /// Both ARN forms a log group carries: `arn` (with the trailing `:*`) and
    /// `logGroupArn` (without it).
    pub async fn group_arns(&self, name: &str) -> (String, String) {
        let group = self
            .describe_group(name)
            .await
            .unwrap_or_else(|| panic!("case {name}: the log group must exist"));
        let member = |key: &str| {
            group
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("case {name}: a log group carries {key}, got {group}"))
                .to_string()
        };
        (member("arn"), member("logGroupArn"))
    }
}

/// The wire error code of an awsJson error body (`__type`, which may carry a namespace).
pub fn error_code(body: &Value) -> String {
    let raw = body
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("an error body must carry __type, got {body}"));
    raw.rsplit(['#', '/']).next().unwrap_or(raw).to_string()
}

/// The ARN that is the handle on the S3 Table Integration `id` in `region`: the one the
/// service that OWNS an S3 Table Integration mints, which is what an `integrationArn` of
/// CloudWatch Logs' S3-table-source family names.
pub fn s3_table_integration_arn(region: &str, id: &str) -> String {
    service_com_amazonaws_observabilityadmin_observabilityadmin::state::s3_table_integration_arn(
        region, id,
    )
}

/// Stand up the S3 Table Integration `id` in `region`, as the service that OWNS one holds
/// it, and answer the ARN that is the handle on it.
///
/// An S3 Table Integration is CloudWatch Observability Admin's record, and that service's
/// own create admits ONE per Region; a suite about what CloudWatch Logs resolves from an
/// integration's ARN needs several of them in one Region, so they are seeded here through
/// that service's own record type on the SHARED engine — the same store its reads serve from
/// — and everything the suite then asserts goes over the wire like any client's call.
pub fn seed_s3_table_integration(logs: &Logs, region: &str, id: &str) -> String {
    use service_com_amazonaws_observabilityadmin_observabilityadmin::state as owner;

    let arn = s3_table_integration_arn(region, id);
    let state = logs
        .engine()
        .state::<owner::ComAmazonawsObservabilityadminObservabilityadminState>();
    state
        .lock()
        .insert_s3_table_integration(owner::StoredS3TableIntegration {
            id: id.to_string(),
            region: region.to_string(),
            arn: arn.clone(),
            created_timestamp_ms: now_ms(),
            ..owner::StoredS3TableIntegration::default()
        });
    arn
}

/// The request id the SDK error envelope in `said` reports, asserted to carry the 8-4-4-4-12
/// lowercase-hex form every AWS request id has.
///
/// Shared here because every suite whose subject is a refusal this service states inside that
/// envelope — the inverted query window, the refusals addressed by id, the parser diagnostic —
/// has to read the id out of the message before it can compare the rest of it, and the id is
/// this response's own rather than anything a case can state.
pub fn envelope_request_id(case: &str, said: &str) -> String {
    let after = said
        .split_once("Request ID: ")
        .unwrap_or_else(|| panic!("case {case}: the envelope names a request id, got {said:?}"))
        .1;
    let request_id = after
        .split_once(';')
        .unwrap_or_else(|| panic!("case {case}: the request id ends its field, got {said:?}"))
        .0
        .to_string();
    assert_request_id_shape(case, &request_id);
    request_id
}

/// The header this protocol names the request a response answers in.
pub const REQUEST_ID_HEADER: &str = "x-amzn-requestid";

/// The id a response REPORTS for the request it answers: the one it names in the header this
/// protocol carries it in, asserted to be there and to carry the form every AWS request id has.
///
/// Shared here because the id an envelope STATES is only a fact about the call when it is the id
/// the response itself reported, so every suite that compares the two reads the reported one the
/// same way.
pub fn reported_request_id(case: &str, headers: &http::HeaderMap) -> String {
    let reported = headers
        .get(REQUEST_ID_HEADER)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_else(|| panic!("case {case}: the response names the request it answers"))
        .to_string();
    assert_request_id_shape(case, &reported);
    reported
}

/// The 8-4-4-4-12 lowercase-hex form every AWS request id has — asserted through [`uuid_form`],
/// the ONE definition of that form in this target, shared by the id a response reports
/// ([`reported_request_id`]) and the id its envelope states ([`envelope_request_id`]).
fn assert_request_id_shape(case: &str, request_id: &str) {
    assert!(
        uuid_form(request_id),
        "case {case}: expected an 8-4-4-4-12 lowercase-hex request id, got {request_id:?}"
    );
}

/// The marker a refusal message states where THIS RESPONSE's request id goes, written out
/// here rather than read from the crate — so a response that leaves it unsubstituted fails
/// the suites that assert a refusal's text.
///
/// A refusal is worded where it is decided and the id a response names its request by is
/// reported where the response is finished, so a message read straight out of the crate
/// states this marker and a message a CLIENT reads states the response's own id.
pub const REQUEST_ID_PLACEHOLDER: &str = "{request-id}";

/// The SDK error envelope this service states a refusal inside: the status and the error code
/// the response answers with, and the request id it reports. ONE definition of its shape,
/// shared by the two readers below.
fn sdk_envelope(status: u16, code: &str, request_id: &str) -> String {
    format!(
        " (Service: AWSLogs; Status Code: {status}; Error Code: {code}; Request ID: \
         {request_id}; Proxy: null)"
    )
}

/// `said` with the SDK error envelope this service states a refusal inside stripped off,
/// having asserted that the envelope reports `status` and `code` — the status and the error
/// code the response itself answers with — and this response's own request id.
///
/// One definition of the envelope's shape, shared with [`envelope_request_id`], so a suite
/// whose subject is the SENTENCE a refusal carries states only that sentence.
pub fn without_sdk_envelope(case: &str, said: &str, status: u16, code: &str) -> String {
    let request_id = envelope_request_id(case, said);
    let envelope = sdk_envelope(status, code, &request_id);
    said.strip_suffix(&envelope)
        .unwrap_or_else(|| {
            panic!("case {case}: expected {envelope:?} after the sentence, got {said:?}")
        })
        .to_string()
}

/// [`without_sdk_envelope`] for a message as the service WORDS it — one read straight out of
/// the crate rather than off the wire, which states [`REQUEST_ID_PLACEHOLDER`] where the id
/// of the response carrying it goes.
pub fn without_worded_sdk_envelope(case: &str, worded: &str, status: u16, code: &str) -> String {
    let envelope = sdk_envelope(status, code, REQUEST_ID_PLACEHOLDER);
    worded
        .strip_suffix(&envelope)
        .unwrap_or_else(|| {
            panic!("case {case}: expected {envelope:?} after the sentence, got {worded:?}")
        })
        .to_string()
}

/// The `SOURCE` command a `StartQuery` request's log-group and time-range PARAMETERS stand
/// for, through to the stage separator that joins it to the submitted pipeline.
///
/// CloudWatch Logs Insights names the log groups to read and the range to read them over
/// INSIDE a query, so a request that names them as parameters states the query those
/// parameters stand for — `SOURCE "<name>"[, "<name>"] START=<ms> END=<ms> | ` and then the
/// submitted text, which is the query the service COMPILES and the text `DescribeQueries`
/// reports. The range is written in the epoch MILLISECONDS that command's arguments carry,
/// while `StartQuery`'s own range is "epoch time, the number of seconds since January 1,
/// 1970" and is inclusive, so the end covers the whole of the second it names.
///
/// Written out here rather than read from the crate, so a service that compiles some other
/// text fails every suite that asserts where a refusal points.
pub fn compiled_prefix(log_group_names: &[&str], start_time_secs: i64, end_time_secs: i64) -> String {
    if log_group_names.is_empty() {
        return String::new();
    }
    let sources: Vec<String> = log_group_names
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect();
    format!(
        "SOURCE {} START={} END={} | ",
        sources.join(", "),
        start_time_secs * 1_000,
        end_time_secs * 1_000 + 999,
    )
}

/// The query the service COMPILES for such a request: the clause its parameters stand for
/// ([`compiled_prefix`]) and then the submitted query string — and the submitted string ALONE
/// when that string selects its own log groups, which leaves the parameters nothing to stand
/// in for ("Or the queryString must include a SOURCE command to select log groups for the
/// query", `StartQuery`).
pub fn compiled_query(
    log_group_names: &[&str],
    start_time_secs: i64,
    end_time_secs: i64,
    query_string: &str,
) -> String {
    let selects_its_own = query_string.split('|').any(|stage| {
        stage.split_whitespace().next().is_some_and(|command| {
            command.eq_ignore_ascii_case("source") || command.eq_ignore_ascii_case("search")
        })
    });
    if selects_its_own {
        return query_string.to_string();
    }
    format!(
        "{}{query_string}",
        compiled_prefix(log_group_names, start_time_secs, end_time_secs)
    )
}

/// How many characters the compiled query puts IN FRONT of the submitted string
/// ([`compiled_query`]) — what every offset a diagnostic states for a place in the submitted
/// text is moved along by.
pub fn compiled_offset(
    log_group_names: &[&str],
    start_time_secs: i64,
    end_time_secs: i64,
    query_string: &str,
) -> usize {
    compiled_query(log_group_names, start_time_secs, end_time_secs, query_string)
        .chars()
        .count()
        - query_string.chars().count()
}

/// The place the compiler's diagnostic states for the character at the CHARACTER offset
/// `offset` of the text it compiled: the line it is on, counted from one, and its position
/// within that line, counted from zero — the way a parser states a place.
pub fn compiled_place(compiled: &str, offset: usize) -> (usize, usize) {
    let before: String = compiled.chars().take(offset).collect();
    let line = before.matches('\n').count() + 1;
    let position = before
        .rsplit_once('\n')
        .map_or(before.as_str(), |(_, last)| last)
        .chars()
        .count();
    (line, position)
}

/// Whether `value` is written in the canonical hyphenated UUID form AWS renders a generated
/// resource id — and every request id — in: five lowercase-hexadecimal groups of 8-4-4-4-12
/// characters.
///
/// THE definition of that form in this target, written out here rather than read from the crate
/// so a value of some other form fails the suites that assert what a create minted or what a
/// response reported ([`assert_request_id_shape`]).
pub fn uuid_form(value: &str) -> bool {
    let groups: Vec<&str> = value.split('-').collect();
    groups.iter().map(|group| group.len()).collect::<Vec<_>>() == vec![8usize, 4, 4, 4, 12]
        && groups.iter().all(|group| {
            group
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        })
}

/// One created query's ARN, asserted to be the identity the SERVICE minted for it: a
/// `scheduled-query` resource of this service in `region`, named by a minted id rather than by
/// the name the create carried.
///
/// Shared here because every suite that reads a scheduled query back has to know what the ARN
/// identifying it looks like, and none of them can predict the id the service minted.
pub fn assert_minted_scheduled_query_arn(case: &str, arn: &str, region: &str, name: &str) {
    let prefix = format!(
        "arn:aws:logs:{region}:{}:scheduled-query:",
        ::engine::emulator_account_id()
    );
    let id = arn.strip_prefix(&prefix).unwrap_or_else(|| {
        panic!("case {case:?}: expected a scheduled-query ARN under {prefix}, got {arn}")
    });
    assert!(
        uuid_form(id),
        "case {case:?}: the ARN names the query by an id the service minted, got {arn}"
    );
    assert_ne!(
        id, name,
        "case {case:?}: the ARN does not echo the name the create carried, got {arn}"
    );
}

/// Wall-clock milliseconds, the unit every CloudWatch Logs timestamp member carries.
pub fn now_ms() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("the clock is after the Unix epoch")
            .as_millis(),
    )
    .expect("the epoch milliseconds fit in an i64")
}

/// Room for a test's own scheduling on top of a span the export-task clock owes, so a sleep
/// that has to land past one of those instants does even on a loaded host.
const EXPORT_SCHEDULING_SLACK_MS: i64 = 1_000;

/// A span of the clock as a [`std::time::Duration`].
fn span(millis: i64) -> std::time::Duration {
    std::time::Duration::from_millis(
        u64::try_from(millis).expect("a span of the clock is not negative"),
    )
}

/// How long to wait to catch a started export task mid-export: past the instant it begins
/// moving data and well before the instant it completes.
///
/// Every export suite waits on the same two spans the create arms, so both waits are derived
/// from those constants here rather than restated — or, worse, hardcoded — once per suite.
pub fn mid_export() -> std::time::Duration {
    span(EXPORT_TASK_RUNNING_DELAY_MS + EXPORT_SCHEDULING_SLACK_MS)
}

/// How long to wait before treating a started export task as finished: past both the spans the
/// create armed. See [`mid_export`].
pub fn past_completion() -> std::time::Duration {
    span(
        EXPORT_TASK_RUNNING_DELAY_MS + EXPORT_TASK_COMPLETION_DELAY_MS + EXPORT_SCHEDULING_SLACK_MS,
    )
}

/// An in-window base timestamp: one hour before the ingestion clock. `PutLogEvents`
/// admits each event against a clock-relative ingestion window (14 days in the past to
/// 2 hours in the future), so a suite whose subject is NOT that window stamps its events
/// from this base plus a small offset and stays comfortably inside it. The window itself
/// is the subject of `tests/all/ingestion_window.rs`.
pub fn base_ms() -> i64 {
    now_ms() - 60 * 60 * 1_000
}

/// A `logEvents` batch for `PutLogEvents`, built from `(timestamp, message)` pairs in the
/// chronological order a batch must be written in. Shared here because every suite that
/// writes events needs it.
pub fn batch(events: &[(i64, &str)]) -> Value {
    Value::Array(
        events
            .iter()
            .map(|(timestamp, message)| serde_json::json!({"timestamp": timestamp, "message": message}))
            .collect(),
    )
}

/// The `message` values of a `GetLogEvents` page, in the order returned. Shared here
/// because every suite that reads events back compares them by message.
pub fn messages(page: &Value) -> Vec<String> {
    page.get("events")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("GetLogEvents must return events, got {page}"))
        .iter()
        .map(|event| {
            event
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_else(|| panic!("every event carries a message, got {event}"))
                .to_string()
        })
        .collect()
}

/// The statuses a detector created at `creation_ms` may be reported in by a read that
/// happened somewhere between `read_from_ms` and `read_to_ms`: a created detector is TRAINING
/// until the clock makes ANALYZING due, and ANALYZING after that.
///
/// A read window that straddles the due instant admits the statuses on both sides of it, so a
/// case asserts what the clock allows and never races it. The instant the transition is due
/// is the one the create stored, which is why the window is computed from the detector's
/// REPORTED creation timestamp.
pub fn admissible_detector_statuses(
    creation_ms: i64,
    read_from_ms: i64,
    read_to_ms: i64,
) -> Vec<&'static str> {
    let analyzing_due = creation_ms + ANOMALY_DETECTOR_ANALYSIS_DELAY_MS;
    let mut admissible = Vec::new();
    if read_from_ms < analyzing_due {
        admissible.push(ANOMALY_DETECTOR_STATUS_TRAINING);
    }
    if read_to_ms >= analyzing_due {
        admissible.push(ANOMALY_DETECTOR_STATUS_ANALYZING);
    }
    admissible
}

/// Record, in the store, that the detector under `arn` has REPORTED the anomaly `anomaly`
/// of the pattern `pattern` — what a detection pass over the watched group's events writes.
///
/// No REQUEST reports an anomaly ("The anomaly detector uses pattern recognition to find
/// anomalies"), so every suite whose subject is what a client then does with a finding —
/// listing it, suppressing it, deleting the detector that holds it — seeds it here, as the
/// modelled `Anomaly` shape, and asserts the rest over the wire.
pub fn report_anomaly(logs: &Logs, arn: &str, anomaly: &str, pattern: &str) {
    let state = logs
        .engine()
        .state::<ComAmazonawsCloudwatchlogsLogs20140328State>();
    let mut store = state.lock();
    let detector = store
        .anomaly_detectors
        .get_mut(arn)
        .unwrap_or_else(|| panic!("the detector under {arn} is stored"));
    let first_seen = now_ms() - 60 * 1_000;
    detector.anomalies.insert(
        anomaly.to_string(),
        Anomaly {
            anomaly_id: anomaly.to_string(),
            pattern_id: pattern.to_string(),
            anomaly_detector_arn: arn.to_string(),
            pattern_string: "ERROR <*> while handling <*>".to_string(),
            first_seen,
            last_seen: first_seen + 30 * 1_000,
            description: "an unusual pattern".to_string(),
            active: true,
            state: ANOMALY_STATE_ACTIVE.to_string(),
            log_samples: vec![LogEvent {
                timestamp: Some(first_seen),
                message: Some("ERROR 42 while handling /orders".to_string()),
            }],
            ..Anomaly::default()
        },
    );
}

/// Bring every log group's next METERING pass due, so the next read reports the volume each
/// group holds now.
///
/// `LogGroup$storedBytes` is the figure the service's metering last measured, on a cycle
/// ([`LOG_GROUP_METERING_INTERVAL_MS`]) far longer than any test's run, so a suite whose
/// subject is the ACCOUNTING — what an ingest adds, what a stream removal takes away, what
/// the per-stream storage ceiling discards — moves the CLOCK that pass hangs off rather than
/// waiting for it: each group's last-metered instant is pushed a whole cycle into the past,
/// and the next read over the wire materialises the pass exactly as it would for any client.
pub fn bring_metering_due(logs: &Logs) {
    let state = logs
        .engine()
        .state::<ComAmazonawsCloudwatchlogsLogs20140328State>();
    let mut store = state.lock();
    for group in store.log_groups.values_mut() {
        group.metered_through_ms = group
            .metered_through_ms
            .saturating_sub(LOG_GROUP_METERING_INTERVAL_MS);
    }
}

/// The `storedBytes` `DescribeLogGroups` reports for the log group under `identifier`, read
/// once that group's metering pass has come round ([`bring_metering_due`]) — so what it
/// answers is the volume the group holds, as the service's next measurement of it.
pub async fn metered_bytes(logs: &Logs, identifier: &str) -> i64 {
    bring_metering_due(logs);
    let group = logs
        .describe_group(identifier)
        .await
        .unwrap_or_else(|| panic!("case {identifier}: the log group must exist"));
    group
        .get("storedBytes")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| panic!("case {identifier}: a log group carries storedBytes, got {group}"))
}

/// The `DeliverySourceStatus` a READ reports for a delivery source the account holds, as the
/// model's `DeliverySourceStatus` enum spells it (`ACTIVE` | `INACTIVE`) — written out here
/// rather than read from the crate, so a projection that reports some other value fails the
/// suites that assert a read.
pub const DELIVERY_SOURCE_READ_STATUS: &str = "ACTIVE";

/// The `deliverySource` a READ of a source reports, given what the PUT that stored it echoed:
/// the stored record, plus the `status` the service decides for a source it holds.
///
/// `PutDeliverySource` reports the record it just wrote, while `GetDeliverySource` and
/// `DescribeDeliverySources` report that record with its status — "a delivery source can have
/// the status `ACTIVE` or `INACTIVE`" — so the two projections differ by exactly this member,
/// and every suite that compares a read against a put echo says so through this one helper.
pub fn delivery_source_as_read(put_reported: &Value) -> Value {
    let mut read = put_reported.clone();
    read["status"] = serde_json::json!(DELIVERY_SOURCE_READ_STATUS);
    read
}

/// A log group plus one stream, both created, with a retention in days when one is
/// given. The whole of this target's core loop starts from this pair, so it lives here
/// rather than once per suite.
pub async fn group_with_stream(
    logs: &Logs,
    group: &str,
    stream: &str,
    retention_in_days: Option<i64>,
) {
    logs.ok("CreateLogGroup", &serde_json::json!({"logGroupName": group}))
        .await;
    if let Some(days) = retention_in_days {
        logs.ok(
            "PutRetentionPolicy",
            &serde_json::json!({"logGroupName": group, "retentionInDays": days}),
        )
        .await;
    }
    logs.ok(
        "CreateLogStream",
        &serde_json::json!({"logGroupName": group, "logStreamName": stream}),
    )
    .await;
}
