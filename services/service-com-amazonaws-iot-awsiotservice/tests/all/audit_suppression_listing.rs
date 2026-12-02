// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP coverage of `ListAuditSuppressions`: the paginated reader over the
//! account's DEVICE DEFENDER AUDIT SUPPRESSIONS, driven against the
//! `CreateAuditSuppression` writer and the `DescribeAuditSuppression` reader of the same
//! pairs, so a listed entry is compared with what the single-suppression reader reports.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` over a restJson1
//! `POST /audit/suppressions/list` request signed for the `iot` signing name — so what is
//! asserted is what an AWS SDK client would see, not an internal function's return value.
//!
//! The rules under test, none of them specific to one suppression:
//!
//! * the listing reports ONE PAGE of the suppressions the account holds, each projected
//!   from the record a create persisted as the members `AuditSuppression` declares —
//!   `checkName`, `resourceIdentifier`, `expirationDate`, `suppressIndefinitely`,
//!   `description` (`smithy_query(query="shape",shape="AuditSuppression")`) — so a listed
//!   entry and `DescribeAuditSuppression` report the same record member for member; an
//!   account holding none is answered an empty list rather than an absent one;
//! * the order is WHEN a suppression expires, in the direction `ascendingOrder` names —
//!   "determines whether suppressions are listed in ascending order by expiration date or
//!   not" — and a suppression that never expires sorts after every dated one in that
//!   ascending order, since no instant it could expire at comes later;
//! * `checkName` and `resourceIdentifier` are OPTIONAL here, unlike the pair that addresses
//!   one suppression, so each is a FILTER: a half the request states selects the
//!   suppressions whose identity carries it (an identifier canonically, so the parts the
//!   request does not name are spelled whichever way), and a half it leaves out selects
//!   them all;
//! * a filter half that could address no suppression at all is refused
//!   `InvalidRequestException` (400) in the wording the rest of this family refuses it in —
//!   a `checkName` outside the catalog of audit checks, a `resourceIdentifier` identifying
//!   no resource — rather than answered with an empty page;
//! * `maxResults` bounds one page — "the maximum number of results to return at one time.
//!   The default is 25" — and `nextToken` resumes the SAME listing exactly where the page
//!   stopped, so walking the token chain visits every suppression once in the listing's
//!   order and the last page carries no token; a token this listing did not issue,
//!   including one issued for the other direction or by another listing of this service, is
//!   refused `InvalidRequestException` (400);
//! * the listing projects the store as it IS and changes nothing a later caller sees: two
//!   identical reads answer identically and every suppression is still readable afterwards.
//!
//! The tables span what those rules generalise over rather than one recorded request: which
//! member of the modelled `ResourceIdentifier` names the resource including a nested one,
//! which audit check is suppressed, which of the two alternative expiration members defines
//! how long a suppression lasts, expiration instants either side of the epoch and two
//! suppressions expiring at the SAME instant, whether an entry carries a description, both
//! directions of the listing, every page size from one to past the number of suppressions
//! held plus the modelled maximum and the absent member, and a store holding from none to
//! more suppressions than one default page.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Map, Value};
use service_com_amazonaws_iot_awsiotservice::state::MAX_LIST_PAGE_SIZE;
use service_com_amazonaws_iot_awsiotservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region this suite signs for.
const REGION: &str = "eu-west-1";

/// The page size a request that names no `maxResults` gets:
/// `ListAuditSuppressions$maxResults` documents "The maximum number of results to return at
/// one time. The default is 25."
const DEFAULT_PAGE_SIZE: usize = 25;

/// A certificate id of the modelled form: `CertificateId` is `length 64..64`,
/// `pattern ^(0x)?[a-fA-F0-9]+$`.
const DEVICE_CERTIFICATE_ID: &str =
    "1f2e3d4c5b6a79880f1e2d3c4b5a69780f1e2d3c4b5a69781f2e3d4c5b6a7988";

/// A second certificate id of that same form, for the CA certificate half of an identifier.
const CA_CERTIFICATE_ID: &str =
    "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";

/// One suppression the table below creates.
struct Row {
    /// The name this case is reported under, also the `clientRequestToken` the create is
    /// made under — "each audit supression must have a unique client request token".
    case: &'static str,
    /// The audit check whose findings the suppression filters out.
    check_name: &'static str,
    /// The `resourceIdentifier` the create sends.
    identifier: Value,
    /// The `resourceIdentifier` a reader has to report back — the one sent, canonicalised:
    /// a nested identifier that names nothing is not part of the identity.
    expected_identifier: Value,
    /// "The epoch timestamp in seconds at which this suppression expires", when the row
    /// carries one; `None` is a row that never expires.
    expiration_date: Option<i64>,
    /// "The description of the audit suppression", when the row carries one.
    description: Option<&'static str>,
}

/// The suppressions the tables create.
///
/// The rows differ along what the rules generalise over: which member of the modelled
/// `ResourceIdentifier` names the resource (including a nested identifier), which audit
/// check is suppressed, which of `expirationDate` and `suppressIndefinitely` defines how
/// long the suppression lasts, expiration instants either side of the epoch, two
/// suppressions expiring at the SAME instant, and whether the suppression carries a
/// description. They are created in an order that is NOT the listing's, so an order that
/// holds by accident is caught.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "dated-ca-certificate",
            check_name: "CA_CERTIFICATE_EXPIRING_CHECK",
            identifier: json!({ "caCertificateId": CA_CERTIFICATE_ID }),
            expected_identifier: json!({ "caCertificateId": CA_CERTIFICATE_ID }),
            expiration_date: Some(1_900_000_000),
            description: Some("reviewed by the fleet team"),
        },
        Row {
            case: "indefinite-device-certificate",
            check_name: "DEVICE_CERTIFICATE_EXPIRING_CHECK",
            identifier: json!({ "deviceCertificateId": DEVICE_CERTIFICATE_ID }),
            expected_identifier: json!({ "deviceCertificateId": DEVICE_CERTIFICATE_ID }),
            expiration_date: None,
            description: None,
        },
        Row {
            case: "dated-client-id",
            check_name: "CONFLICTING_CLIENT_IDS_CHECK",
            identifier: json!({ "clientId": "shop-floor-sensor-7" }),
            expected_identifier: json!({ "clientId": "shop-floor-sensor-7" }),
            expiration_date: Some(1_700_000_000),
            description: None,
        },
        Row {
            // The same check over a DIFFERENT resource, expiring at the SAME instant as the
            // row above: the listing's order has to stay total where two suppressions share
            // the instant it orders them by.
            case: "dated-client-id-twin",
            check_name: "CONFLICTING_CLIENT_IDS_CHECK",
            identifier: json!({ "clientId": "shop-floor-sensor-8" }),
            expected_identifier: json!({ "clientId": "shop-floor-sensor-8" }),
            expiration_date: Some(1_700_000_000),
            description: Some(""),
        },
        Row {
            // `Timestamp` carries no range at all, so an instant BEFORE the epoch is one
            // the listing has to order like any other.
            case: "dated-before-the-epoch",
            check_name: "LOGGING_DISABLED_CHECK",
            identifier: json!({ "account": "000000000000" }),
            expected_identifier: json!({ "account": "000000000000" }),
            expiration_date: Some(-1_000_000),
            description: Some("logging handled by the platform account"),
        },
        Row {
            case: "indefinite-policy-version",
            check_name: "IOT_POLICY_OVERLY_PERMISSIVE_CHECK",
            identifier: json!({
                "policyVersionIdentifier": {
                    "policyName": "fleet-wide-publish",
                    "policyVersionId": "3",
                },
                // A nested identifier with no member set names nothing, so neither the
                // stored identity nor a filter over it carries it.
                "issuerCertificateIdentifier": {},
            }),
            expected_identifier: json!({
                "policyVersionIdentifier": {
                    "policyName": "fleet-wide-publish",
                    "policyVersionId": "3",
                },
            }),
            expiration_date: None,
            description: Some("legacy policy, migration tracked"),
        },
        Row {
            case: "dated-role-alias",
            check_name: "IOT_ROLE_ALIAS_OVERLY_PERMISSIVE_CHECK",
            identifier: json!({
                "roleAliasArn": "arn:aws:iot:eu-west-1:000000000000:rolealias/credential-alias",
            }),
            expected_identifier: json!({
                "roleAliasArn": "arn:aws:iot:eu-west-1:000000000000:rolealias/credential-alias",
            }),
            expiration_date: Some(2_100_000_000),
            description: None,
        },
    ]
}

impl Row {
    /// The `CreateAuditSuppression` body this row asks for: how long it lasts is ONE of the
    /// two alternative members, never both.
    fn create_body(&self) -> Value {
        let mut request = Map::new();
        request.insert("checkName".to_string(), json!(self.check_name));
        request.insert("resourceIdentifier".to_string(), self.identifier.clone());
        match self.expiration_date {
            Some(expiration_date) => {
                request.insert("expirationDate".to_string(), json!(expiration_date));
            }
            None => {
                request.insert("suppressIndefinitely".to_string(), json!(true));
            }
        }
        if let Some(description) = self.description {
            request.insert("description".to_string(), json!(description));
        }
        request.insert("clientRequestToken".to_string(), json!(self.case));
        Value::Object(request)
    }

    /// The body addressing this row's suppression: the pair alone.
    fn lookup(&self) -> Value {
        json!({
            "checkName": self.check_name,
            "resourceIdentifier": self.identifier.clone(),
        })
    }

    /// The entry a listing must report for this row, apart from the `expirationDate` — a
    /// timestamp, which the wire carries as a number and every assertion compares
    /// numerically ([`entry_sort_key`]).
    fn expected_entry(&self) -> Value {
        let mut expected = Map::new();
        expected.insert("checkName".to_string(), json!(self.check_name));
        expected.insert(
            "resourceIdentifier".to_string(),
            self.expected_identifier.clone(),
        );
        if self.expiration_date.is_none() {
            expected.insert("suppressIndefinitely".to_string(), json!(true));
        }
        if let Some(description) = self.description {
            expected.insert("description".to_string(), json!(description));
        }
        Value::Object(expected)
    }

    /// WHERE this row sits in the listing's order: the instant it expires at, and nothing
    /// for a suppression that never expires — which comes after every dated one.
    fn sort_key(&self) -> Option<i64> {
        self.expiration_date
    }
}

/// How this service states that a `checkName` names no audit check.
fn unknown_check_message(check_name: &str) -> String {
    format!("Invalid audit check name: {check_name}")
}

/// How this service states that a `resourceIdentifier` identifies no resource.
const UNIDENTIFIED_RESOURCE_MESSAGE: &str = "resourceIdentifier must identify a resource";

/// The identity of one listed entry: the pair that identifies the suppression it reports.
fn identity(entry: &Value) -> (Value, Value) {
    (
        entry["checkName"].clone(),
        entry["resourceIdentifier"].clone(),
    )
}

/// The instant an entry expires at, and `None` for one that never expires — the key the
/// listing's order is over.
fn entry_sort_key(entry: &Value) -> Option<i64> {
    entry.get("expirationDate").and_then(Value::as_f64).map(|seconds| seconds as i64)
}

/// One emulator: the shared engine plus a router with this service mounted.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(engine));
        Self { router }
    }

    async fn dispatch(&self, method: &str, path: &str, body: Option<&Value>) -> Reply {
        let host = format!("iot.{REGION}.amazonaws.com");
        let payload = body.map_or_else(Bytes::new, |value| Bytes::from(value.to_string()));
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://{host}{path}"))
            .header("host", host)
            .header("content-type", "application/json")
            // The credential scope names the `iot` signing name the model's
            // `aws.auth#sigv4` trait declares, which is what routes the request.
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/iot/aws4_request, \
                     SignedHeaders=host, Signature=0123456789abcdef"
                ),
            )
            .body(payload)
            .expect("the audit-suppression request is well formed");
        Reply::of(self.router.dispatch(request).await)
    }

    /// Create `row`'s suppression and require it to succeed.
    async fn create(&self, row: &Row) {
        let reply = self
            .dispatch("POST", "/audit/suppressions/create", Some(&row.create_body()))
            .await;
        assert_eq!(
            reply.status, 200,
            "case {}: expected CreateAuditSuppression to answer 200, got {} body {}",
            row.case,
            reply.status,
            reply.text()
        );
    }

    /// Create a suppression of one check over `client_id`, for the tables that only care
    /// how MANY suppressions the account holds. `index` orders them by expiration date, so
    /// the listing's order is known without knowing how ties are broken.
    async fn create_dated(&self, index: usize) {
        let body = json!({
            "checkName": "CONFLICTING_CLIENT_IDS_CHECK",
            "resourceIdentifier": { "clientId": format!("client-{index:03}") },
            "expirationDate": 1_000_000_000 + index as i64,
            "clientRequestToken": format!("dated-{index:03}"),
        });
        let reply = self
            .dispatch("POST", "/audit/suppressions/create", Some(&body))
            .await;
        assert_eq!(
            reply.status, 200,
            "case dated-{index:03}: expected CreateAuditSuppression to answer 200, got {} body {}",
            reply.status,
            reply.text()
        );
    }

    /// One page of the listing, as the request the caller made.
    async fn list(&self, request: &Value) -> Reply {
        self.dispatch("POST", "/audit/suppressions/list", Some(request))
            .await
    }

    /// One page of the listing, required to succeed: its entries and the token it issued.
    async fn page(&self, case: &str, request: &Value) -> (Vec<Value>, Option<String>) {
        let reply = self.list(request).await;
        assert_eq!(
            reply.status, 200,
            "case {case}: expected ListAuditSuppressions to answer 200 for {request}, got {} \
             body {}",
            reply.status,
            reply.text()
        );
        let body = reply.json();
        let entries = body["suppressions"].as_array().cloned().unwrap_or_else(|| {
            panic!(
                "case {case}: expected a suppressions list, got {}",
                reply.text()
            )
        });
        let token = body["nextToken"].as_str().map(str::to_string);
        (entries, token)
    }

    /// Walk the whole listing `request` names, answering every entry in the order the pages
    /// reported them and the length of each page.
    async fn walk(&self, case: &str, request: &Value) -> (Vec<Value>, Vec<usize>) {
        let mut entries = Vec::new();
        let mut lengths = Vec::new();
        let mut token: Option<String> = None;
        // A listing of a bounded store terminates; the bound keeps a token chain that never
        // ends from looping forever.
        for _ in 0..rows().len() + DEFAULT_PAGE_SIZE + 8 {
            let mut page_request = request.clone();
            if let Some(token) = &token {
                page_request["nextToken"] = json!(token);
            }
            let (page, next) = self.page(case, &page_request).await;
            lengths.push(page.len());
            entries.extend(page);
            match next {
                None => return (entries, lengths),
                Some(next) => token = Some(next),
            }
        }
        panic!("case {case}: the token chain did not end after {lengths:?}");
    }

    /// What `DescribeAuditSuppression` reports for `row`'s pair.
    async fn describe(&self, row: &Row) -> Value {
        let reply = self
            .dispatch(
                "POST",
                "/audit/suppressions/describe",
                Some(&row.lookup()),
            )
            .await;
        assert_eq!(
            reply.status, 200,
            "case {}: expected DescribeAuditSuppression to answer 200, got {} body {}",
            row.case,
            reply.status,
            reply.text()
        );
        reply.json()
    }

    /// A `nextToken` ANOTHER listing of this service issued: the thing registry's, over a
    /// store holding more things than one page.
    async fn foreign_next_token(&self) -> String {
        for thing_name in ["thing-one", "thing-two"] {
            let reply = self
                .dispatch("POST", &format!("/things/{thing_name}"), Some(&json!({})))
                .await;
            assert_eq!(
                reply.status, 200,
                "case setup: expected CreateThing to answer 200 for {thing_name}, got {} body {}",
                reply.status,
                reply.text()
            );
        }
        let reply = self.dispatch("GET", "/things?maxResults=1", None).await;
        assert_eq!(
            reply.status, 200,
            "case setup: expected ListThings to answer 200, got {} body {}",
            reply.status,
            reply.text()
        );
        reply.json()["nextToken"]
            .as_str()
            .unwrap_or_else(|| {
                panic!("case setup: ListThings issued no nextToken: {}", reply.text())
            })
            .to_string()
    }

    /// An emulator holding every row of the table.
    async fn with_every_row() -> (Self, Vec<Row>) {
        let emulator = Self::new();
        let rows = rows();
        for row in &rows {
            emulator.create(row).await;
        }
        (emulator, rows)
    }
}

/// A dispatched response, reduced to what the assertions read.
struct Reply {
    status: u16,
    body: Bytes,
}

impl Reply {
    fn of(response: http::Response<Bytes>) -> Self {
        Self {
            status: response.status().as_u16(),
            body: response.into_body(),
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|e| panic!("response body is not JSON ({e}): {}", self.text()))
    }

    /// The error code a restJson1 error response carries.
    fn error_code(&self) -> String {
        self.json()["__type"]
            .as_str()
            .unwrap_or_else(|| panic!("no __type in {}", self.text()))
            .to_string()
    }

    /// The message a restJson1 error response carries.
    fn error_message(&self) -> String {
        self.json()["message"]
            .as_str()
            .unwrap_or_else(|| panic!("no message in {}", self.text()))
            .to_string()
    }
}

/// The request that lists everything in `ascendingOrder`'s direction.
fn whole_listing(ascending_order: bool) -> Value {
    json!({ "ascendingOrder": ascending_order })
}

#[tokio::test]
async fn an_account_holding_no_suppression_is_listed_empty() {
    let emulator = Emulator::new();

    for ascending_order in [true, false] {
        let case = format!("no suppression, ascendingOrder={ascending_order}");
        let (entries, token) = emulator.page(&case, &whole_listing(ascending_order)).await;
        assert!(
            entries.is_empty(),
            "case {case}: expected an empty list, got {entries:?}"
        );
        assert_eq!(
            token, None,
            "case {case}: expected no nextToken, got {token:?}"
        );
    }
}

#[tokio::test]
async fn the_listing_reports_every_suppression_as_the_record_the_create_persisted() {
    let (emulator, rows) = Emulator::with_every_row().await;

    let (entries, token) = emulator.page("every row", &whole_listing(true)).await;
    assert_eq!(
        token, None,
        "case every row: {} suppressions fit one default page, so expected no nextToken, got \
         {token:?}",
        rows.len()
    );

    // Every row is reported exactly once, each as the members `AuditSuppression` declares:
    // the pair that identifies it, how long it lasts and what it is for.
    let mut reported: Vec<Value> = entries
        .iter()
        .map(without_expiration_date)
        .collect();
    reported.sort_by_key(Value::to_string);
    let mut expected: Vec<Value> = rows.iter().map(Row::expected_entry).collect();
    expected.sort_by_key(Value::to_string);
    assert_eq!(
        reported, expected,
        "case every row: expected the account's suppressions as AuditSuppression entries, got \
         {entries:?}"
    );

    // And the instant each one expires at is the instant its create stated.
    for row in &rows {
        let entry = entry_of(&entries, row);
        assert_eq!(
            entry_sort_key(entry),
            row.sort_key(),
            "case {}: expected the expirationDate the create stated, got {entry:?}",
            row.case
        );
    }
}

/// One listed entry with the `expirationDate` taken out, so the rest is compared as JSON
/// while the timestamp is compared numerically.
fn without_expiration_date(entry: &Value) -> Value {
    let mut entry = entry.clone();
    if let Some(members) = entry.as_object_mut() {
        members.remove("expirationDate");
    }
    entry
}

/// The entry a listing reported for `row`'s suppression.
fn entry_of<'a>(entries: &'a [Value], row: &Row) -> &'a Value {
    entries
        .iter()
        .find(|entry| {
            identity(entry) == (json!(row.check_name), row.expected_identifier.clone())
        })
        .unwrap_or_else(|| {
            panic!(
                "case {}: the listing must report the suppression, got {entries:?}",
                row.case
            )
        })
}

#[tokio::test]
async fn every_listed_entry_is_what_the_single_suppression_reader_reports() {
    let (emulator, rows) = Emulator::with_every_row().await;

    let (entries, _) = emulator.page("projection", &whole_listing(true)).await;
    for row in &rows {
        let description = emulator.describe(row).await;
        let entry = entry_of(&entries, row);
        for member in [
            "checkName",
            "resourceIdentifier",
            "expirationDate",
            "suppressIndefinitely",
            "description",
        ] {
            assert_eq!(
                entry.get(member),
                description.get(member),
                "case {}: the listing and DescribeAuditSuppression must agree on {member}, got \
                 {:?} and {:?}",
                row.case,
                entry.get(member),
                description.get(member)
            );
        }
    }
}

#[tokio::test]
async fn the_listing_orders_suppressions_by_when_they_expire_in_either_direction() {
    let (emulator, rows) = Emulator::with_every_row().await;

    for ascending_order in [true, false] {
        let case = format!("ascendingOrder={ascending_order}");
        let (entries, _) = emulator.page(&case, &whole_listing(ascending_order)).await;
        assert_eq!(
            entries.len(),
            rows.len(),
            "case {case}: expected every suppression on one page, got {entries:?}"
        );

        // The key the order is over: the instant a suppression expires at, with one that
        // never expires after every dated one in the ascending direction.
        let keys: Vec<Option<i64>> = entries.iter().map(entry_sort_key).collect();
        for pair in keys.windows(2) {
            let (left, right) = (pair[0], pair[1]);
            let ordered = match (left, right) {
                // A dated suppression and an indefinite one: the dated one comes first
                // ascending, last descending.
                (Some(_), None) => ascending_order,
                (None, Some(_)) => !ascending_order,
                // Two indefinite suppressions share the position the order is over.
                (None, None) => true,
                (Some(left), Some(right)) => {
                    if ascending_order {
                        left <= right
                    } else {
                        left >= right
                    }
                }
            };
            assert!(
                ordered,
                "case {case}: expected expiration order, got {left:?} before {right:?} in \
                 {keys:?}"
            );
        }

        // And the direction really is the other one's: the two listings report the same
        // suppressions, sequenced by the same key the other way round.
        let expected: Vec<Option<i64>> = {
            let mut sorted: Vec<Option<i64>> = rows.iter().map(Row::sort_key).collect();
            // `None` (never expires) is the LAST position of all, so it sorts above every
            // dated instant rather than below them.
            sorted.sort_by_key(|key| key.map_or((1, 0), |instant| (0, instant)));
            if !ascending_order {
                sorted.reverse();
            }
            sorted
        };
        assert_eq!(
            keys, expected,
            "case {case}: expected the expiration sequence {expected:?}, got {keys:?}"
        );
    }
}

#[tokio::test]
async fn a_filter_selects_the_suppressions_whose_identity_carries_it() {
    let (emulator, rows) = Emulator::with_every_row().await;

    // Each case: the filter, and the cases of the rows it must select.
    let twins: Vec<&Row> = rows
        .iter()
        .filter(|row| row.check_name == "CONFLICTING_CLIENT_IDS_CHECK")
        .collect();
    let policy_row = rows
        .iter()
        .find(|row| row.case == "indefinite-policy-version")
        .expect("the table holds the policy-version row");
    let certificate_row = rows
        .iter()
        .find(|row| row.case == "indefinite-device-certificate")
        .expect("the table holds the device-certificate row");

    let cases: Vec<(&str, Value, Vec<&str>)> = vec![
        (
            "no filter at all",
            json!({}),
            rows.iter().map(|row| row.case).collect(),
        ),
        (
            "by a check two suppressions share",
            json!({ "checkName": "CONFLICTING_CLIENT_IDS_CHECK" }),
            twins.iter().map(|row| row.case).collect(),
        ),
        (
            "by a check one suppression carries",
            json!({ "checkName": certificate_row.check_name }),
            vec![certificate_row.case],
        ),
        (
            "by a check no suppression carries",
            json!({ "checkName": "DEVICE_CERTIFICATE_SHARED_CHECK" }),
            vec![],
        ),
        (
            "by one resource",
            json!({ "resourceIdentifier": certificate_row.identifier.clone() }),
            vec![certificate_row.case],
        ),
        (
            // The identifier canonicalised: the request spells the nested identifier it
            // does not name differently from the create, and still selects the same record.
            "by one resource spelled another way",
            json!({
                "resourceIdentifier": {
                    "policyVersionIdentifier": {
                        "policyName": "fleet-wide-publish",
                        "policyVersionId": "3",
                    },
                },
            }),
            vec![policy_row.case],
        ),
        (
            "by both halves",
            json!({
                "checkName": policy_row.check_name,
                "resourceIdentifier": policy_row.identifier.clone(),
            }),
            vec![policy_row.case],
        ),
        (
            // One half of one suppression and the other half of another names no
            // suppression at all.
            "by halves of two suppressions",
            json!({
                "checkName": certificate_row.check_name,
                "resourceIdentifier": policy_row.identifier.clone(),
            }),
            vec![],
        ),
        (
            "by a resource no suppression is about",
            json!({ "resourceIdentifier": { "clientId": "no-such-client" } }),
            vec![],
        ),
    ];

    for (case, filter, selected) in cases {
        let mut request = filter.clone();
        request["ascendingOrder"] = json!(true);
        let (entries, token) = emulator.page(case, &request).await;
        assert_eq!(
            token, None,
            "case {case}: the selection fits one default page, so expected no nextToken, got \
             {token:?}"
        );

        let mut reported: Vec<(Value, Value)> = entries.iter().map(identity).collect();
        reported.sort_by_key(|identity| format!("{identity:?}"));
        let mut expected: Vec<(Value, Value)> = selected
            .iter()
            .map(|case| {
                let row = rows
                    .iter()
                    .find(|row| row.case == *case)
                    .unwrap_or_else(|| panic!("case {case}: the table holds the row"));
                (json!(row.check_name), row.expected_identifier.clone())
            })
            .collect();
        expected.sort_by_key(|identity| format!("{identity:?}"));
        assert_eq!(
            reported, expected,
            "case {case}: expected the suppressions {selected:?}, got {entries:?}"
        );
    }
}

#[tokio::test]
async fn a_filter_half_no_suppression_could_carry_is_refused() {
    let (emulator, rows) = Emulator::with_every_row().await;

    let cases: Vec<(&str, Value, String)> = vec![
        (
            "a check outside the catalog",
            json!({ "checkName": "NOT_AN_AUDIT_CHECK" }),
            unknown_check_message("NOT_AN_AUDIT_CHECK"),
        ),
        (
            "a check of the wrong case",
            json!({ "checkName": "logging_disabled_check" }),
            unknown_check_message("logging_disabled_check"),
        ),
        (
            "an empty check name",
            json!({ "checkName": "" }),
            unknown_check_message(""),
        ),
        (
            "an identifier with no member set",
            json!({ "resourceIdentifier": {} }),
            UNIDENTIFIED_RESOURCE_MESSAGE.to_string(),
        ),
        (
            "an identifier whose nested identifiers name nothing",
            json!({
                "resourceIdentifier": {
                    "policyVersionIdentifier": {},
                    "issuerCertificateIdentifier": {},
                },
            }),
            UNIDENTIFIED_RESOURCE_MESSAGE.to_string(),
        ),
    ];

    for (case, filter, message) in cases {
        let reply = emulator.list(&filter).await;
        assert_eq!(
            reply.status, 400,
            "case {case}: expected ListAuditSuppressions to refuse {filter} with 400, got {} \
             body {}",
            reply.status,
            reply.text()
        );
        assert_eq!(
            reply.error_code(),
            "InvalidRequestException",
            "case {case}: expected the modelled InvalidRequestException, got {}",
            reply.text()
        );
        assert_eq!(
            reply.error_message(),
            message,
            "case {case}: expected the refusal to state the rule, got {}",
            reply.text()
        );
    }

    // The refusals left the listing itself untouched.
    let (entries, _) = emulator.page("after the refusals", &whole_listing(true)).await;
    assert_eq!(
        entries.len(),
        rows.len(),
        "case after the refusals: expected the {} suppressions still listed, got {entries:?}",
        rows.len()
    );
}

#[tokio::test]
async fn every_page_size_walks_every_suppression_exactly_once() {
    let (emulator, rows) = Emulator::with_every_row().await;

    for ascending_order in [true, false] {
        // The order one page reports, which paging must reproduce exactly.
        let (whole, _) = emulator
            .page("one page", &whole_listing(ascending_order))
            .await;

        // Every page size from one to past the number of suppressions held, plus the
        // published maximum of the modelled `MaxResults` (range 1..250) and the absent
        // member.
        let page_sizes: Vec<Option<i32>> = vec![
            Some(1),
            Some(2),
            Some(rows.len() as i32 - 1),
            Some(rows.len() as i32),
            Some(rows.len() as i32 + 1),
            Some(MAX_LIST_PAGE_SIZE),
            None,
        ];
        for max_results in page_sizes {
            let case = format!("ascendingOrder={ascending_order} maxResults={max_results:?}");
            let mut request = whole_listing(ascending_order);
            if let Some(max_results) = max_results {
                request["maxResults"] = json!(max_results);
            }
            let (entries, lengths) = emulator.walk(&case, &request).await;
            assert_eq!(
                entries, whole,
                "case {case}: paging must walk the listing's order exactly once, got pages of \
                 {lengths:?}"
            );

            let bound = max_results.unwrap_or(DEFAULT_PAGE_SIZE as i32) as usize;
            for (page_number, length) in lengths.iter().enumerate() {
                assert!(
                    *length <= bound,
                    "case {case}: page {page_number} holds {length} entries, more than the page \
                     bound {bound}"
                );
            }
            // Only the LAST page of a listing may be short: a token is issued while
            // suppressions remain, not instead of filling a page.
            for (page_number, length) in lengths
                .iter()
                .enumerate()
                .take(lengths.len().saturating_sub(1))
            {
                assert_eq!(
                    *length, bound,
                    "case {case}: page {page_number} is short at {length} entries while the \
                     listing continues"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_request_naming_no_page_size_is_bounded_at_the_documented_default() {
    let emulator = Emulator::new();
    // One suppression more than a default page holds, so the default bound is observable at
    // all; their expiration dates ascend with the index, so the listing's order is known.
    let held = DEFAULT_PAGE_SIZE + 1;
    for index in 0..held {
        emulator.create_dated(index).await;
    }

    let (first, token) = emulator
        .page("default page size", &whole_listing(true))
        .await;
    assert_eq!(
        first.len(),
        DEFAULT_PAGE_SIZE,
        "case default page size: expected {DEFAULT_PAGE_SIZE} entries on the first page, got {}",
        first.len()
    );
    let token = token.unwrap_or_else(|| {
        panic!("case default page size: expected a nextToken while {held} suppressions are held")
    });

    let mut request = whole_listing(true);
    request["nextToken"] = json!(token);
    let (second, last_token) = emulator.page("default page size, page two", &request).await;
    assert_eq!(
        second.len(),
        held - DEFAULT_PAGE_SIZE,
        "case default page size, page two: expected the remaining {} entries, got {}",
        held - DEFAULT_PAGE_SIZE,
        second.len()
    );
    assert_eq!(
        last_token, None,
        "case default page size, page two: the last page carries no token, got {last_token:?}"
    );

    let walked: Vec<Option<i64>> = first
        .iter()
        .chain(second.iter())
        .map(entry_sort_key)
        .collect();
    let expected: Vec<Option<i64>> = (0..held)
        .map(|index| Some(1_000_000_000 + index as i64))
        .collect();
    assert_eq!(
        walked, expected,
        "case default page size: the two pages must walk every suppression once in expiration \
         order"
    );
}

#[tokio::test]
async fn a_token_this_listing_did_not_issue_is_refused() {
    let (emulator, rows) = Emulator::with_every_row().await;

    // A token of THIS listing, to alter: the one its first page of one issues.
    let mut one_at_a_time = whole_listing(true);
    one_at_a_time["maxResults"] = json!(1);
    let (_, issued) = emulator.page("issued", &one_at_a_time).await;
    let issued = issued.expect("case issued: expected a nextToken on a page of one");
    let mut flipped: Vec<char> = issued.chars().collect();
    flipped[0] = if flipped[0] == 'a' { 'b' } else { 'a' };
    let flipped: String = flipped.into_iter().collect();

    // A token of the SAME listing walked the OTHER way: a position in one direction's order
    // means something else in the other's.
    let mut other_direction = whole_listing(false);
    other_direction["maxResults"] = json!(1);
    let (_, other_direction_token) = emulator.page("other direction", &other_direction).await;
    let other_direction_token =
        other_direction_token.expect("case other direction: expected a nextToken");

    // A token of the same direction under a DIFFERENT filter: the rows it walks are not
    // these rows.
    let mut filtered = whole_listing(true);
    filtered["maxResults"] = json!(1);
    filtered["checkName"] = json!("CONFLICTING_CLIENT_IDS_CHECK");
    let (_, filtered_token) = emulator.page("filtered", &filtered).await;
    let filtered_token = filtered_token.expect("case filtered: expected a nextToken");

    let cases: Vec<(&str, String)> = vec![
        ("not a token at all", "not-a-token".to_string()),
        ("an empty token", String::new()),
        // Hex of a payload with no listing scope in it, so the token decodes and still
        // names no listing.
        ("a token with no scope", ::hex::encode("alpha")),
        ("an altered token of this listing", flipped),
        ("a token of the other direction", other_direction_token),
        ("a token of another filter", filtered_token),
        // A token another listing of this service issued: the thing registry's.
        ("another listing's token", emulator.foreign_next_token().await),
    ];

    for (case, token) in cases {
        let mut request = whole_listing(true);
        request["nextToken"] = json!(token);
        let reply = emulator.list(&request).await;
        assert_eq!(
            reply.status, 400,
            "case {case}: expected ListAuditSuppressions to refuse the token with 400, got {} \
             body {}",
            reply.status,
            reply.text()
        );
        assert_eq!(
            reply.error_code(),
            "InvalidRequestException",
            "case {case}: expected the modelled InvalidRequestException, got {}",
            reply.text()
        );
        assert!(
            !reply.error_message().is_empty(),
            "case {case}: the refusal states why the token was not accepted, got {}",
            reply.text()
        );
    }

    // The refusals left the listing itself untouched.
    let (entries, _) = emulator.page("after the refusals", &whole_listing(true)).await;
    assert_eq!(
        entries.len(),
        rows.len(),
        "case after the refusals: expected the {} suppressions still listed, got {entries:?}",
        rows.len()
    );
}

#[tokio::test]
async fn reading_the_listing_changes_nothing_a_later_caller_sees() {
    let (emulator, rows) = Emulator::with_every_row().await;

    let mut paged = whole_listing(true);
    paged["maxResults"] = json!(2);
    let (first, first_token) = emulator.page("first read", &paged).await;
    let (second, second_token) = emulator.page("second read", &paged).await;
    assert_eq!(
        (first, first_token),
        (second, second_token),
        "case repeated read: two identical listings must answer identically"
    );

    // And every suppression is still readable, member for member, after the reads.
    for row in &rows {
        let description = emulator.describe(row).await;
        let expected = row.expected_entry();
        for (member, value) in expected.as_object().expect("the entry is an object") {
            assert_eq!(
                description.get(member),
                Some(value),
                "case {}: expected the record the create persisted after the listings, got \
                 {description:?}",
                row.case
            );
        }
        assert_eq!(
            entry_sort_key(&description),
            row.sort_key(),
            "case {}: expected the expirationDate the create stated after the listings, got \
             {description:?}",
            row.case
        );
    }
}
