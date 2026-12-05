// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the IAM role each DESTINATION of a scheduled query delivers results
//! under (`S3Configuration$roleArn`, "The ARN of the IAM role that grants permissions to write
//! query results to the specified Amazon S3 destination", and
//! `LookupTableConfiguration$roleArn`, the role that "grants permissions to create or update the
//! lookup table with query results").
//!
//! The rule under test: a destination's role must be an IAM ROLE ARN of one of the AWS
//! partitions AND hold at least the one character its shape floors it at
//! (`smithy_query(query="shape",shape="RoleArn")`, `@length(min: 1)`, no `@pattern`) — so a
//! non-empty value that is not a role ARN is refused just as an empty one is, and a value that
//! fails BOTH is reported with both. Every violation of every destination the write states comes
//! back in ONE refusal, counted by its envelope, and each clause names the role at the
//! AUTH-CONFIGURATION ELEMENT that carries it
//! (`destinationAuthConfigurations.<position>.member.roleArn`, the one-based position of that
//! destination in the request) rather than at the position the model nests the role at.
//!
//! The rule holds for both writes that state a destination configuration —
//! `CreateScheduledQuery` and `UpdateScheduledQuery` — so a destination the create refuses
//! cannot be written by the update either, and a refused write stores nothing.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — and reads the
//! accepted configuration back through `GetScheduledQuery`, so what is asserted is what a client
//! observes.
//!
//! The table spans what the rule generalises over: the FORM of the value (a role of each
//! partition, a role under a path, a value that is no ARN, an ARN of another service, an IAM ARN
//! of another resource kind, an account id of the wrong width, a role with no name, an IAM ARN
//! carrying a Region, a partition outside the published set, a value of one space, and the empty
//! value that fails the floor as well), WHICH destination carries it (the S3 destination, the
//! lookup table, and both at once, which is what makes the element position observable), and
//! WHICH write states it.

use serde_json::{json, Map, Value};

use crate::harness::Logs;

/// The operations that state a destination configuration.
const CREATE: &str = "CreateScheduledQuery";
const UPDATE: &str = "UpdateScheduledQuery";
const GET: &str = "GetScheduledQuery";

/// The code the scheduled-query family refuses a parameter outside its constraint with.
const VALIDATION: &str = "ValidationException";

/// The code a write refused because the query it addresses is not there answers with, which is
/// what proves a refused write stored nothing.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// The IAM role every accepted case executes under — a role of this account, as a role passed to
/// the service must be.
const EXECUTION_ROLE: &str = "arn:aws:iam::000000000000:role/scheduled-query-execution";

/// A delivery role every accepted destination is configured with.
const DELIVERY_ROLE: &str = "arn:aws:iam::000000000000:role/scheduled-query-delivery";

/// The S3 destination every case delivers to (`S3Configuration$destinationIdentifier`, "The
/// Amazon S3 URI where query results are delivered").
const S3_URI: &str = "s3://scheduled-query-results/orders";

/// The lookup table every case that names one refreshes
/// (`LookupTableConfiguration$tableName`, alphanumerics and underscores).
const TABLE_NAME: &str = "orders_lookup";

/// The expression a role ARN is held to, pinned LITERALLY here rather than read from the crate,
/// so a class that is wrong but consistent with the implementation cannot pass. It is the IAM
/// role ARN class, rendered unanchored as this service renders a published expression.
const ROLE_ARN_PATTERN: &str =
    r"arn:(?:aws|aws-cn|aws-us-gov|aws-iso-{0,1}[a-z]{0,1}):iam::([0-9]{12}):role\/(.+)";

/// The characters a role ARN must hold at least: `RoleArn` carries `@length(min: 1)`.
const MIN_ROLE_ARN_CHARS: usize = 1;

/// Which destination of a write carries the role a case is about.
#[derive(Clone, Copy, Debug)]
enum Destination {
    /// The S3 destination alone, which is then the write's only auth configuration.
    S3,
    /// The lookup table alone, likewise the only one.
    LookupTable,
    /// Both destinations at once, with the role under test on the S3 one.
    BothOnS3,
    /// Both destinations at once, with the role under test on the lookup table.
    BothOnLookupTable,
}

impl Destination {
    /// The `destinationConfiguration` this destination states, with `role_arn` on the
    /// destination under test and [`DELIVERY_ROLE`] on the other one.
    fn configuration(self, role_arn: &str) -> Value {
        let s3 = |role: &str| json!({"destinationIdentifier": S3_URI, "roleArn": role});
        let table = |role: &str| json!({"tableName": TABLE_NAME, "roleArn": role});
        match self {
            Self::S3 => json!({"s3Configuration": s3(role_arn)}),
            Self::LookupTable => json!({"lookupTableConfiguration": table(role_arn)}),
            Self::BothOnS3 => json!({
                "s3Configuration": s3(role_arn),
                "lookupTableConfiguration": table(DELIVERY_ROLE),
            }),
            Self::BothOnLookupTable => json!({
                "s3Configuration": s3(DELIVERY_ROLE),
                "lookupTableConfiguration": table(role_arn),
            }),
        }
    }

    /// The ONE-BASED position of the auth configuration carrying the role under test: one per
    /// destination the write states, in the order `DestinationConfiguration` declares them.
    fn position(self) -> usize {
        match self {
            Self::S3 | Self::LookupTable | Self::BothOnS3 => 1,
            Self::BothOnLookupTable => 2,
        }
    }
}

/// The member a clause about the role at `position` names.
fn role_member(position: usize) -> String {
    format!("destinationAuthConfigurations.{position}.member.roleArn")
}

/// One clause of a refusal: the position and the requirement it failed, in the one subject form
/// this service states — the member and nothing of the value submitted there.
fn clause(member: &str, requirement: &str) -> String {
    format!("Value at '{member}' failed to satisfy constraint: {requirement}")
}

/// The requirement a value outside the role class fails.
fn class_requirement() -> String {
    format!("Member must satisfy regular expression pattern: {ROLE_ARN_PATTERN}")
}

/// The requirement a value shorter than the floor fails.
fn floor_requirement() -> String {
    format!("Member must have length greater than or equal to {MIN_ROLE_ARN_CHARS}")
}

/// The whole refusal message over `clauses`: AWS's envelope, counting them.
fn envelope(clauses: &[String]) -> String {
    match clauses {
        [one] => format!("1 validation error detected: {one}"),
        many => format!(
            "{} validation errors detected: {}",
            many.len(),
            many.join("; ")
        ),
    }
}

/// A create body for `name` with whatever `extras` adds, stating every member a create must.
fn create_body(name: &str, extras: Value) -> Value {
    let mut body = Map::new();
    body.insert("name".to_string(), json!(name));
    body.insert("queryLanguage".to_string(), json!("CWLI"));
    body.insert(
        "queryString".to_string(),
        json!("fields @timestamp, @message"),
    );
    body.insert("scheduleExpression".to_string(), json!("cron(0 * * * ? *)"));
    body.insert("executionRoleArn".to_string(), json!(EXECUTION_ROLE));
    if let Value::Object(extras) = extras {
        for (key, value) in extras {
            body.insert(key, value);
        }
    }
    Value::Object(body)
}

/// An update body addressing `identifier` with whatever `extras` adds.
fn update_body(identifier: &str, extras: Value) -> Value {
    let mut body = Map::new();
    body.insert("identifier".to_string(), json!(identifier));
    body.insert("queryLanguage".to_string(), json!("CWLI"));
    body.insert("queryString".to_string(), json!("fields @message"));
    body.insert("scheduleExpression".to_string(), json!("cron(5 * * * ? *)"));
    body.insert("executionRoleArn".to_string(), json!(EXECUTION_ROLE));
    if let Value::Object(extras) = extras {
        for (key, value) in extras {
            body.insert(key, value);
        }
    }
    Value::Object(body)
}

/// The roles the class ADMITS: one of each partition the expression names, and a role under a
/// path. Source: the published expression above.
const ADMITTED: [(&str, &str); 6] = [
    ("the standard partition", "arn:aws:iam::000000000000:role/delivery"),
    ("the China partition", "arn:aws-cn:iam::123456789012:role/delivery"),
    (
        "the GovCloud partition",
        "arn:aws-us-gov:iam::123456789012:role/delivery",
    ),
    ("an ISO partition", "arn:aws-iso:iam::123456789012:role/delivery"),
    (
        "an ISO-B partition",
        "arn:aws-iso-b:iam::123456789012:role/delivery",
    ),
    (
        "a role under a path",
        "arn:aws:iam::123456789012:role/service-role/delivery",
    ),
];

/// The roles the class REFUSES, every one of them a non-empty value the shape's own floor
/// admits: so each is refused on the class alone, with ONE clause.
const OUTSIDE_THE_CLASS: [(&str, &str); 8] = [
    ("not an ARN at all", "scheduled-query-delivery"),
    (
        "an ARN of another service",
        "arn:aws:logs:eu-west-2:000000000000:log-group:/aws/lambda/orders",
    ),
    (
        "an IAM user rather than a role",
        "arn:aws:iam::000000000000:user/someone",
    ),
    ("an account id that is too short", "arn:aws:iam::12345:role/svc"),
    ("a role with no name", "arn:aws:iam::000000000000:role/"),
    (
        "an IAM ARN naming a Region",
        "arn:aws:iam:eu-west-2:000000000000:role/svc",
    ),
    (
        "a partition outside the published set",
        "arn:acme:iam::000000000000:role/svc",
    ),
    ("a value that is only a space", " "),
];

/// Every destination kind, so each case runs against the S3 destination, the lookup table and
/// both at once — which is what makes the element position the clause names observable.
const DESTINATIONS: [Destination; 4] = [
    Destination::S3,
    Destination::LookupTable,
    Destination::BothOnS3,
    Destination::BothOnLookupTable,
];

/// A role inside the class is TAKEN by both writes, on every destination, and read back on the
/// stored query exactly as it was stated.
#[tokio::test]
async fn a_destination_role_inside_the_class_is_stored_and_reported() {
    let logs = Logs::new();
    for (row, (case, role)) in ADMITTED.into_iter().enumerate() {
        for (column, destination) in DESTINATIONS.into_iter().enumerate() {
            let configuration = destination.configuration(role);
            let name = format!("delivery-{row}-{column}");
            let created = logs
                .ok(
                    CREATE,
                    &create_body(&name, json!({"destinationConfiguration": configuration})),
                )
                .await;
            assert!(
                created.get("scheduledQueryArn").is_some(),
                "case {case:?} on {destination:?}: expected the query created, got {created}"
            );
            let read = logs.ok(GET, &json!({"identifier": &name})).await;
            assert_eq!(
                read.get("destinationConfiguration"),
                Some(&configuration),
                "case {case:?} on {destination:?}: expected {configuration}, got {read}"
            );

            // The same role on the same destination, stated by the UPDATE of a query created
            // with the other delivery role, is written and read back too.
            let updated = format!("{name}-updated");
            logs.ok(
                CREATE,
                &create_body(
                    &updated,
                    json!({"destinationConfiguration": destination.configuration(DELIVERY_ROLE)}),
                ),
            )
            .await;
            logs.ok(
                UPDATE,
                &update_body(
                    &updated,
                    json!({"destinationConfiguration": configuration.clone()}),
                ),
            )
            .await;
            let read = logs.ok(GET, &json!({"identifier": &updated})).await;
            assert_eq!(
                read.get("destinationConfiguration"),
                Some(&configuration),
                "case {case:?} on {destination:?} through the update: expected {configuration}, \
                 got {read}"
            );
        }
    }
}

/// A role outside the class is refused — on the create and on the update alike — with ONE clause
/// stating the class, at the auth-configuration element carrying that destination's role, and
/// nothing is stored for it.
#[tokio::test]
async fn a_destination_role_outside_the_class_is_refused_at_its_element() {
    let logs = Logs::new();
    // One stored query for the update cases to address, so a refusal cannot be its absence.
    const STORED: &str = "delivery-role-rules";
    logs.ok(
        CREATE,
        &create_body(
            STORED,
            json!({"destinationConfiguration": Destination::S3.configuration(DELIVERY_ROLE)}),
        ),
    )
    .await;
    let before = logs.ok(GET, &json!({"identifier": STORED})).await;

    for (case, role) in OUTSIDE_THE_CLASS {
        for destination in DESTINATIONS {
            let expected = envelope(&[clause(
                &role_member(destination.position()),
                &class_requirement(),
            )]);
            let configuration = destination.configuration(role);

            let (code, message) = logs
                .refusal(
                    CREATE,
                    &create_body(
                        "delivery-role-refused",
                        json!({"destinationConfiguration": configuration.clone()}),
                    ),
                )
                .await;
            assert_eq!(
                code, VALIDATION,
                "case {case:?} on {destination:?} on {CREATE}: expected {VALIDATION}, got {code} \
                 {message:?}"
            );
            assert_eq!(
                message, expected,
                "case {case:?} on {destination:?} on {CREATE}: expected {expected:?}, got \
                 {message:?}"
            );

            let (code, message) = logs
                .refusal(
                    UPDATE,
                    &update_body(
                        STORED,
                        json!({"destinationConfiguration": configuration.clone()}),
                    ),
                )
                .await;
            assert_eq!(
                code, VALIDATION,
                "case {case:?} on {destination:?} on {UPDATE}: expected {VALIDATION}, got {code} \
                 {message:?}"
            );
            assert_eq!(
                message, expected,
                "case {case:?} on {destination:?} on {UPDATE}: expected {expected:?}, got \
                 {message:?}"
            );
        }
    }

    // A refused write stores nothing and writes nothing: the create's query is not there, and
    // the stored query is exactly as it stood.
    let code = logs
        .err(GET, &json!({"identifier": "delivery-role-refused"}))
        .await;
    assert_eq!(
        code, NOT_FOUND,
        "a refused create stores no query, got {code}"
    );
    let after = logs.ok(GET, &json!({"identifier": STORED})).await;
    assert_eq!(
        after, before,
        "a refused update leaves the query as it stood, got {after}"
    );
}

/// A role that fails BOTH constraints — the empty value, which is outside the class and under
/// the floor — is reported with BOTH clauses in one envelope, the class first and the floor
/// second, each at that destination's own element; and two destinations whose roles both fail
/// both are reported with all four, in the order of the elements they belong to.
#[tokio::test]
async fn a_destination_role_failing_both_constraints_states_both_clauses() {
    let logs = Logs::new();
    for destination in DESTINATIONS {
        let member = role_member(destination.position());
        let expected = envelope(&[
            clause(&member, &class_requirement()),
            clause(&member, &floor_requirement()),
        ]);
        let (code, message) = logs
            .refusal(
                CREATE,
                &create_body(
                    "delivery-role-empty",
                    json!({"destinationConfiguration": destination.configuration("")}),
                ),
            )
            .await;
        assert_eq!(
            code, VALIDATION,
            "case the empty role on {destination:?}: expected {VALIDATION}, got {code} {message:?}"
        );
        assert_eq!(
            message, expected,
            "case the empty role on {destination:?}: expected {expected:?}, got {message:?}"
        );
    }

    // Both destinations stated, both roles empty: one clause per violation, grouped by the
    // element each belongs to and counted by the envelope.
    let first = role_member(1);
    let second = role_member(2);
    let expected = envelope(&[
        clause(&first, &class_requirement()),
        clause(&first, &floor_requirement()),
        clause(&second, &class_requirement()),
        clause(&second, &floor_requirement()),
    ]);
    let (code, message) = logs
        .refusal(
            CREATE,
            &create_body(
                "delivery-roles-empty",
                json!({"destinationConfiguration": {
                    "s3Configuration": {"destinationIdentifier": S3_URI, "roleArn": ""},
                    "lookupTableConfiguration": {"tableName": TABLE_NAME, "roleArn": ""},
                }}),
            ),
        )
        .await;
    assert_eq!(
        code, VALIDATION,
        "case both roles empty: expected {VALIDATION}, got {code} {message:?}"
    );
    assert_eq!(
        message, expected,
        "case both roles empty: expected {expected:?}, got {message:?}"
    );
}
