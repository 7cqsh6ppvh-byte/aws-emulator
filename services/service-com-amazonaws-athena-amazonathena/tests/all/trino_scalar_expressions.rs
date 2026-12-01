// SPDX-License-Identifier: CC0-1.0

//! The SCALAR EXPRESSIONS of Athena's own SQL, end to end through `StartQueryExecution`.
//!
//! The rules under test:
//!
//! * every scalar reading of Athena's SQL library — the math, string, regular-expression, JSON
//!   and calendar readings — is available to a query, and the value and the type each column
//!   reports are the ones that reading's own signature states;
//! * the syntax forms of that SQL the engine has no production for — an array written out,
//!   `try_cast`, a time span added to a date/time value, a zone conversion, and `position(x IN
//!   y)` — parse and evaluate;
//! * a cast to a date/time type keeps the WHOLE value the text names, at the type's own
//!   precision, and a text that names no such value fails the execution;
//! * arithmetic whose answer is outside its own type, and a division by zero, fail the
//!   execution rather than answering a value;
//! * the case mappings map every letter that has another case, not the ASCII ones alone.
//!
//! Each suite is a TABLE whose rows differ along what the rule generalises over: the reading
//! called, the type of the values it is given, where the value comes from (written out, or read
//! from a catalogued column), the bounds of the type an answer has to fit, and the script a
//! letter belongs to.
//!
//! Every Athena call goes through the same `MultiServiceRouter` the emulator boots, with Glue
//! and Amazon S3 mounted on the same shared engine, so the one table these suites read is a
//! real catalog table over real objects.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_athena_amazonathena::state::{QUERY_STATE_FAILED, QUERY_STATE_SUCCEEDED};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is signed for.
const REGION: &str = "us-east-1";

/// The bucket this suite keeps its data and its results in.
const BUCKET: &str = "athena-trino-scalars";

/// Where the queries write their results.
const OUTPUT_LOCATION: &str = "s3://athena-trino-scalars/results/";

/// The database the table below is registered in.
const DATABASE: &str = "trino_scalar_db";

/// The table whose columns the readings are also applied to, so the rule is exercised over
/// STORED values and not only over values written out.
const TABLE: &str = "readings";

/// The rows of [`TABLE`], as the delimited text its object holds: a name carrying non-ASCII
/// letters, and a whole number the catalog declares as a 32-bit integer.
const TABLE_ROWS: &str = "ÄÉÖ,10\nlamp,20\n";

/// How long a poll waits for a started query to settle. Generous: what is asserted is the state
/// the execution reaches, never how fast the host reached it.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);

/// How long one poll sleeps before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// A SigV4 `Authorization` header naming `service` in its credential scope — the routing key the
/// router claims a request by. Nothing is verified: this harness turns request authentication
/// off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host;x-amz-target, Signature=not-verified"
    )
}

/// Athena, Glue and Amazon S3 mounted on ONE shared engine, the way the router mounts every
/// service.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_athena_amazonathena::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(service_com_amazonaws_glue_awsglue::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        engine,
    ));
    router
}

/// One Athena call that must answer 200.
async fn athena_ok(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AmazonAthena.{operation}"))
        .header("authorization", authorization("athena"))
        .body(bytes::Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    assert_eq!(
        status, 200,
        "case {case:?}: Athena {operation} must answer 200, got {status} with {parsed}"
    );
    parsed
}

/// Write one object at `path`, which for a bare bucket name creates the bucket.
async fn s3_put(router: &MultiServiceRouter, path: &str, body: &str) {
    let request = http::Request::builder()
        .method("PUT")
        .uri(path)
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("authorization", authorization("s3"))
        .body(bytes::Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    assert!(
        response.status().is_success(),
        "setup: writing s3://{path} must succeed, got {}",
        response.status()
    );
}

/// Run `sql` to a terminal state and answer the execution it settled as, with the id it was
/// started under.
async fn run(router: &MultiServiceRouter, case: &str, sql: &str) -> (String, Value) {
    let started = athena_ok(
        router,
        case,
        "StartQueryExecution",
        &json!({
            "QueryString": sql,
            "QueryExecutionContext": { "Database": DATABASE },
            "ResultConfiguration": { "OutputLocation": OUTPUT_LOCATION },
        }),
    )
    .await;
    let id = started["QueryExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a query execution id, got {started}"))
        .to_string();
    let waited = Instant::now();
    loop {
        let body = athena_ok(
            router,
            case,
            "GetQueryExecution",
            &json!({ "QueryExecutionId": id }),
        )
        .await;
        let execution = body["QueryExecution"].clone();
        let state = execution["Status"]["State"].as_str().unwrap_or_default();
        if state == QUERY_STATE_SUCCEEDED || state == QUERY_STATE_FAILED {
            return (id, execution);
        }
        assert!(
            waited.elapsed() < SETTLE_DEADLINE,
            "case {case:?}: the execution never reached a terminal state, last saw {execution}"
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One row of a result set, as the text each of its values carries.
type ResultRow = Vec<Option<String>>;

/// What one read answered: the type each of its columns reports, and its data rows.
struct Answer {
    /// The type each column reports, in projection order.
    types: Vec<String>,
    /// The data rows, without the column-label row a read of a DML result set carries.
    rows: Vec<ResultRow>,
}

/// Run `sql`, require it SUCCEEDED, and answer what it reported.
async fn read_of(router: &MultiServiceRouter, case: &str, sql: &str) -> Answer {
    let (id, execution) = run(router, case, sql).await;
    assert_eq!(
        execution["Status"]["State"].as_str(),
        Some(QUERY_STATE_SUCCEEDED),
        "case {case:?}: {sql} must succeed, got {execution}"
    );
    let body = athena_ok(
        router,
        case,
        "GetQueryResults",
        &json!({ "QueryExecutionId": id, "MaxResults": 100 }),
    )
    .await;
    let types = body["ResultSet"]["ResultSetMetadata"]["ColumnInfo"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|column| column["Type"].as_str().unwrap_or_default().to_string())
        .collect();
    let rows = body["ResultSet"]["Rows"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .skip(1)
        .map(|row| {
            row["Data"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .map(|datum| datum["VarCharValue"].as_str().map(str::to_string))
                .collect()
        })
        .collect();
    Answer { types, rows }
}

/// Stand the suite's bucket, database, object and table up.
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    s3_put(&router, &format!("/{BUCKET}"), "").await;
    s3_put(
        &router,
        &format!("/{BUCKET}/data/{TABLE}/rows.csv"),
        TABLE_ROWS,
    )
    .await;
    for sql in [
        format!("CREATE DATABASE `{DATABASE}`"),
        format!(
            "CREATE EXTERNAL TABLE `{DATABASE}`.`{TABLE}` (`name` string, `amount` int) \
             ROW FORMAT DELIMITED FIELDS TERMINATED BY ',' STORED AS TEXTFILE \
             LOCATION 's3://{BUCKET}/data/{TABLE}/'"
        ),
    ] {
        let (_, execution) = run(&router, "setup", &sql).await;
        assert_eq!(
            execution["Status"]["State"].as_str(),
            Some(QUERY_STATE_SUCCEEDED),
            "setup: {sql} must succeed, got {execution}"
        );
    }
    router
}

/// One row of a reading table: what the row is, the projected expression, the value it must
/// answer, and the type the column it leaves reports.
type Reading = (&'static str, &'static str, Option<&'static str>, &'static str);

/// Assert every row of a reading table, each as its own one-column query.
async fn each_reading(router: &MultiServiceRouter, rows: &[Reading]) {
    for (case, projected, expected, reported) in rows {
        let answer = read_of(router, case, &format!("SELECT {projected} AS answered")).await;
        assert_eq!(
            answer.rows,
            vec![vec![expected.map(str::to_string)]],
            "case {case:?}: expected {expected:?} from {projected}, got {:?}",
            answer.rows
        );
        assert_eq!(
            answer.types,
            vec![(*reported).to_string()],
            "case {case:?}: expected the column to report {reported}, got {:?}",
            answer.types
        );
    }
}

/// Whether `value` is written as a zoned instant to the millisecond: a calendar day, a time of
/// day with three digits after the point, and the zone it is stated in.
fn is_zoned_to_the_millisecond(value: &str) -> bool {
    let Some((calendar, zone)) = value.rsplit_once(' ') else {
        return false;
    };
    let Some((day, time)) = calendar.split_once(' ') else {
        return false;
    };
    let digits = |text: &str, held: usize| {
        text.len() == held && text.chars().all(|digit| digit.is_ascii_digit())
    };
    let dated = day.split('-').collect::<Vec<&str>>();
    let Some((clock, fraction)) = time.split_once('.') else {
        return false;
    };
    let timed = clock.split(':').collect::<Vec<&str>>();
    !zone.is_empty()
        && matches!(dated.as_slice(), [year, month, day]
            if digits(year, 4) && digits(month, 2) && digits(day, 2))
        && matches!(timed.as_slice(), [hour, minute, second]
            if digits(hour, 2) && digits(minute, 2) && digits(second, 2))
        && digits(fraction, 3)
}

/// RULE: every scalar reading of Athena's SQL library is available to a query, and the value and
/// the type the column it leaves reports are the ones that reading's own signature states.
///
/// The rows differ along the family the reading belongs to, the types of the values it is given,
/// and whether its signature fixes the result type or takes it from its argument.
#[tokio::test]
async fn every_scalar_reading_of_athenas_library_answers_what_its_signature_states() {
    let router = seeded().await;

    let rows: Vec<Reading> = vec![
        // MATH: a reading over an exact value answers an exact one, and one Trino types as a
        // double answers a double.
        ("the ceiling of an exact value", "ceil(1.2)", Some("2"), "integer"),
        ("the same under its other name", "ceiling(1.2)", Some("2"), "integer"),
        ("the floor of one", "floor(1.7)", Some("1"), "integer"),
        ("a power", "power(2, 10)", Some("1024.0"), "double"),
        ("a square root", "sqrt(16)", Some("4.0"), "double"),
        ("a remainder", "mod(7, 3)", Some("1"), "integer"),
        ("a natural logarithm", "ln(1)", Some("0.0"), "double"),
        ("a value moved toward zero", "truncate(-1.7)", Some("-1"), "integer"),
        // STRING: a position is a whole number, a truth value a boolean, and the rest character
        // data.
        ("where a substring stands", "strpos('hello', 'l')", Some("3"), "bigint"),
        (
            "a substring the string does not hold",
            "strpos('hello', 'z')",
            Some("0"),
            "bigint",
        ),
        ("a left padding", "lpad('7', 3, '0')", Some("007"), "varchar"),
        ("a right padding", "rpad('7', 3, '0')", Some("700"), "varchar"),
        ("a reversed string", "reverse('abc')", Some("cba"), "varchar"),
        (
            "whether a string begins with another",
            "starts_with('abc', 'ab')",
            Some("true"),
            "boolean",
        ),
        (
            "one field of a split string",
            "split_part('a,b,c', ',', 2)",
            Some("b"),
            "varchar",
        ),
        ("the character a code point names", "chr(65)", Some("A"), "varchar"),
        ("the code point a character has", "codepoint('A')", Some("65"), "integer"),
        // REGULAR EXPRESSIONS.
        (
            "whether a pattern is found in a string",
            "regexp_like('GET /api/v1/items 200', ' [0-9]{3}$')",
            Some("true"),
            "boolean",
        ),
        (
            "a pattern that is not found",
            "regexp_like('GET /api/v1/items', ' [0-9]{3}$')",
            Some("false"),
            "boolean",
        ),
        (
            "the text one capturing group holds",
            "regexp_extract('GET /api/v1/items 200', '/api/(v[0-9]+)/', 1)",
            Some("v1"),
            "varchar",
        ),
        (
            "every match replaced",
            "regexp_replace('a1b22c', '[0-9]+', '#')",
            Some("a#b#c"),
            "varchar",
        ),
        // JSON.
        (
            "a scalar read out of a document",
            "json_extract_scalar('{\"user\":{\"id\":42}}', '$.user.id')",
            Some("42"),
            "varchar",
        ),
        (
            "a fragment of a document, written back out",
            "json_format(json_extract('{\"a\":[1,2]}', '$.a'))",
            Some("[1,2]"),
            "varchar",
        ),
        (
            "a whole document parsed and written back out",
            "json_format(json_parse('{\"k\":true}'))",
            Some("{\"k\":true}"),
            "varchar",
        ),
        // CALENDAR: a field and a difference are whole numbers, and an arithmetic answer is a
        // value of the type it was applied to.
        (
            "a difference in days",
            "date_diff('day', date '2024-01-01', date '2024-01-04')",
            Some("3"),
            "bigint",
        ),
        (
            "the first day of a month",
            "day(date_trunc('month', date '2024-03-05'))",
            Some("1"),
            "bigint",
        ),
        ("the year of a date", "year(date '2024-03-05')", Some("2024"), "bigint"),
        (
            "the weekday of a date, Monday first",
            "day_of_week(date '2024-03-05')",
            Some("2"),
            "bigint",
        ),
        (
            "a date moved along the calendar, which is still a date",
            "date_add('day', 3, date '2024-01-29')",
            Some("2024-02-01"),
            "date",
        ),
        (
            "an instant truncated, which is still an instant",
            "date_trunc('month', timestamp '2024-03-05 06:07:08')",
            Some("2024-03-01 00:00:00"),
            "timestamp",
        ),
    ];

    each_reading(&router, &rows).await;

    // Over a CATALOGUED column, so the readings answer over stored values and not only over
    // values written out.
    let stored = read_of(
        &router,
        "the readings over a catalogued column",
        &format!(
            "SELECT lower(name) AS folded, strpos(name, 'a') AS at, sqrt(amount) AS root \
             FROM `{DATABASE}`.`{TABLE}` WHERE amount = 20"
        ),
    )
    .await;
    assert_eq!(
        stored.rows,
        vec![vec![
            Some("lamp".to_string()),
            Some("2".to_string()),
            Some("4.47213595499958".to_string()),
        ]],
        "case the readings over a catalogued column: got {:?}",
        stored.rows
    );

    // The CURRENT instant is one instant for the whole run and carries the zone it is stated
    // in, so two readings of it inside one statement are equal.
    let now = read_of(
        &router,
        "the current instant",
        "SELECT current_timestamp AS ts, now() = current_timestamp AS same, \
         year(current_date) >= 2024 AS recent",
    )
    .await;
    assert_eq!(
        now.types,
        vec![
            "timestamp with time zone".to_string(),
            "boolean".to_string(),
            "boolean".to_string(),
        ],
        "case the current instant: got {:?}",
        now.types
    );
    let instant = now
        .rows
        .first()
        .and_then(|row| row.first().cloned())
        .flatten()
        .unwrap_or_default();
    assert!(
        is_zoned_to_the_millisecond(&instant),
        "case the current instant: expected a zoned instant to the millisecond, got {instant:?}"
    );
    assert_eq!(
        now.rows.first().and_then(|row| row.get(1).cloned()).flatten(),
        Some("true".to_string()),
        "case the current instant: two readings of it in one statement must be equal, got {:?}",
        now.rows
    );
    assert_eq!(
        now.rows.first().and_then(|row| row.get(2).cloned()).flatten(),
        Some("true".to_string()),
        "case the current day: it must stand in this decade, got {:?}",
        now.rows
    );
}

/// RULE: the syntax forms of Athena's SQL the engine has no production for parse and evaluate,
/// and each column reports the type that form's own value has.
///
/// The rows differ along the form written, the type of the value it produces, the unit and the
/// direction of a time span, and whether the form stands in the select list or in a relation.
#[tokio::test]
async fn the_syntax_forms_of_athenas_sql_parse_and_evaluate() {
    let router = seeded().await;

    let rows: Vec<Reading> = vec![
        (
            "the size of an array written out",
            "cardinality(ARRAY[1, 2, 3])",
            Some("3"),
            "bigint",
        ),
        (
            "an element of one, counted from one",
            "element_at(ARRAY['a', 'b'], 2)",
            Some("b"),
            "varchar",
        ),
        (
            "whether an array holds a value",
            "contains(ARRAY[1, 2], 2)",
            Some("true"),
            "boolean",
        ),
        (
            "the elements written out with a delimiter",
            "array_join(ARRAY['x', 'y'], '-')",
            Some("x-y"),
            "varchar",
        ),
        (
            "a cast that answers NULL for a value it cannot read",
            "try_cast('abc' AS integer)",
            None,
            "integer",
        ),
        (
            "the same cast over a value it can",
            "try_cast('42' AS integer)",
            Some("42"),
            "integer",
        ),
        (
            "a cast to a calendar day that answers NULL",
            "try_cast('abc' AS date)",
            None,
            "date",
        ),
        (
            "a month added to the last day of a month",
            "date '2024-01-31' + interval '1' month",
            Some("2024-02-29"),
            "date",
        ),
        (
            "a day taken off a date",
            "date '2024-01-31' - interval '1' day",
            Some("2024-01-30"),
            "date",
        ),
        (
            "minutes added to an instant",
            "timestamp '2024-01-01 00:00:00' + interval '90' minute",
            Some("2024-01-01 01:30:00"),
            "timestamp",
        ),
        (
            "an instant re-stated in another zone",
            "timestamp '2012-10-31 01:00 UTC' AT TIME ZONE 'America/Los_Angeles'",
            Some("2012-10-30 18:00:00 America/Los_Angeles"),
            "timestamp with time zone",
        ),
        (
            "where a substring stands, written as a position",
            "position('l' IN 'hello')",
            Some("3"),
            "bigint",
        ),
        (
            "a position the string does not hold",
            "position('z' IN 'hello')",
            Some("0"),
            "bigint",
        ),
    ];

    each_reading(&router, &rows).await;

    // An array a statement reads its ROWS from still names those rows, one per element.
    let unnested = read_of(
        &router,
        "the rows an array written out names",
        "SELECT x FROM UNNEST(ARRAY[3, 1, 2]) AS t(x) ORDER BY x",
    )
    .await;
    assert_eq!(
        unnested.rows,
        vec![
            vec![Some("1".to_string())],
            vec![Some("2".to_string())],
            vec![Some("3".to_string())],
        ],
        "case the rows an array written out names: got {:?}",
        unnested.rows
    );
}

/// RULE: a cast to a date/time type keeps the WHOLE value its text names, rendered at the type's
/// own precision; a text that names no value of that type fails the execution.
///
/// The rows differ along the type cast to, the form the text is written in, the precision the
/// type declares, and the type the value is read FROM.
#[tokio::test]
async fn a_cast_to_a_date_or_time_type_keeps_the_whole_value() {
    let router = seeded().await;

    let rows: Vec<Reading> = vec![
        (
            "a calendar day",
            "CAST('2024-01-02' AS date)",
            Some("2024-01-02"),
            "date",
        ),
        (
            "an instant, which the type carries three digits of",
            "CAST('2024-01-01 10:00:00.000' AS timestamp)",
            Some("2024-01-01 10:00:00.000"),
            "timestamp",
        ),
        (
            "an instant written without a fraction at all",
            "CAST('2024-01-01 10:00:00' AS timestamp)",
            Some("2024-01-01 10:00:00.000"),
            "timestamp",
        ),
        (
            "an instant read as a calendar day",
            "CAST('2024-01-02 10:00:00' AS date)",
            Some("2024-01-02"),
            "date",
        ),
        (
            "a time of day",
            "CAST('10:00:00' AS time)",
            Some("10:00:00.000"),
            "time",
        ),
        (
            "an instant at a precision the type declares",
            "CAST('2024-01-01 10:00:00.123456' AS timestamp(6))",
            Some("2024-01-01 10:00:00.123456"),
            "timestamp",
        ),
        (
            "a calendar day read as an instant, which stands at the start of that day",
            "CAST(date '2024-01-02' AS timestamp)",
            Some("2024-01-02 00:00:00.000"),
            "timestamp",
        ),
        (
            "an instant read as the zoned type",
            "CAST('2024-01-01 10:00:00' AS timestamp with time zone)",
            Some("2024-01-01 10:00:00.000 UTC"),
            "timestamp with time zone",
        ),
    ];

    each_reading(&router, &rows).await;

    // A text that names no value of the type the cast names fails the execution, naming the
    // class, the type and the value.
    for (case, projected, named) in [
        ("a text that is no calendar day", "CAST('not a date' AS date)", "date"),
        (
            "a text that is no instant",
            "CAST('2024-13-01 10:00:00' AS timestamp)",
            "timestamp",
        ),
    ] {
        let (_, execution) = run(&router, case, &format!("SELECT {projected} AS answered")).await;
        assert_eq!(
            execution["Status"]["State"].as_str(),
            Some(QUERY_STATE_FAILED),
            "case {case:?}: {projected} must fail the execution, got {execution}"
        );
        let reason = execution["Status"]["StateChangeReason"]
            .as_str()
            .unwrap_or_default();
        assert!(
            reason.contains("INVALID_CAST_ARGUMENT") && reason.contains(named),
            "case {case:?}: expected the cast's own class and the type {named:?}, got {reason:?}"
        );
    }
}

/// RULE: arithmetic whose answer is outside the type the expression itself has, and a division
/// by zero, fail the execution; an answer the type does hold is the value the operator computed.
///
/// The rows span the operators, both exact-integer widths, each width's published bounds and one
/// value past them, the approximate path, and an operand whose type comes from a catalogued
/// column rather than from a literal.
#[tokio::test]
async fn arithmetic_outside_its_own_type_fails_the_execution() {
    let router = seeded().await;
    let from = format!("FROM `{DATABASE}`.`{TABLE}` WHERE amount = 10");

    // (case, the statement submitted, the words the refusal must carry)
    let refused: Vec<(&str, String, &str)> = vec![
        (
            "the largest 32-bit value plus one",
            "SELECT 2147483647 + 1 AS answered".to_string(),
            "integer addition overflow",
        ),
        (
            "the smallest 32-bit value minus one",
            "SELECT -2147483648 - 1 AS answered".to_string(),
            "integer subtraction overflow",
        ),
        (
            "a 32-bit product outside the type",
            "SELECT 2147483647 * 2 AS answered".to_string(),
            "integer multiplication overflow",
        ),
        (
            "the largest 64-bit value plus one",
            "SELECT 9223372036854775807 + 1 AS answered".to_string(),
            "bigint addition overflow",
        ),
        (
            "a quotient by zero",
            "SELECT 1 / 0 AS answered".to_string(),
            "Division by zero",
        ),
        (
            "a remainder by zero",
            "SELECT 7 % 0 AS answered".to_string(),
            "Division by zero",
        ),
        (
            "a quotient by zero over an approximate value",
            "SELECT 1.5 / 0 AS answered".to_string(),
            "Division by zero",
        ),
        (
            "a quotient by zero over a catalogued column",
            format!("SELECT amount / 0 AS answered {from}"),
            "Division by zero",
        ),
    ];

    for (case, sql, words) in &refused {
        let (_, execution) = run(&router, case, sql).await;
        assert_eq!(
            execution["Status"]["State"].as_str(),
            Some(QUERY_STATE_FAILED),
            "case {case:?}: {sql} must fail the execution, got {execution}"
        );
        let reason = execution["Status"]["StateChangeReason"]
            .as_str()
            .unwrap_or_default();
        assert!(
            reason.contains(words),
            "case {case:?}: expected the refusal to carry {words:?}, got {reason:?}"
        );
    }

    let held: Vec<Reading> = vec![
        (
            "the largest 32-bit value itself",
            "2147483646 + 1",
            Some("2147483647"),
            "integer",
        ),
        (
            "the smallest 32-bit value itself",
            "-2147483647 - 1",
            Some("-2147483648"),
            "integer",
        ),
        (
            "a sum of whole numbers the narrow type does not hold, which is a wider one",
            "9223372036854775000 + 1",
            Some("9223372036854775001"),
            "bigint",
        ),
        (
            "the same sum once an operand is read to the wider type",
            "CAST(2147483647 AS bigint) + 1",
            Some("2147483648"),
            "bigint",
        ),
        (
            "a quotient of whole numbers, which is cut toward zero",
            "7 / 2",
            Some("3"),
            "integer",
        ),
        (
            "the same quotient of negative values",
            "-7 / 2",
            Some("-3"),
            "integer",
        ),
        ("a remainder", "7 % 3", Some("1"), "integer"),
        (
            "a product over an approximate value",
            "1.5 * 2",
            Some("3.0"),
            "double",
        ),
    ];

    each_reading(&router, &held).await;

    // The width comes from the type the CATALOG declares the column, so arithmetic over a
    // 32-bit column is held to 32 bits whatever values the rows carry.
    let stored = read_of(
        &router,
        "arithmetic over a catalogued column",
        &format!("SELECT amount + 1 AS answered {from}"),
    )
    .await;
    assert_eq!(
        stored.rows,
        vec![vec![Some("11".to_string())]],
        "case arithmetic over a catalogued column: got {:?}",
        stored.rows
    );
    assert_eq!(
        stored.types,
        vec!["integer".to_string()],
        "case arithmetic over a catalogued column: got {:?}",
        stored.types
    );
}

/// RULE: the case mappings map every letter that has another case, not the ASCII ones alone, so
/// the round trip through both of them is the value it started as.
///
/// The rows differ along the script the letters belong to, whether a mapping changes the length
/// of the value, and whether the value is written out or read from a catalogued column.
#[tokio::test]
async fn the_case_mappings_map_every_letter_that_has_another_case() {
    let router = seeded().await;

    let rows: Vec<Reading> = vec![
        (
            "accented Latin letters, folded down",
            "lower('ÄÉÖ AB')",
            Some("äéö ab"),
            "varchar",
        ),
        (
            "the same letters, folded up",
            "upper('äéö ab')",
            Some("ÄÉÖ AB"),
            "varchar",
        ),
        (
            "the round trip through both mappings",
            "lower(upper('äéö ab')) = 'äéö ab'",
            Some("true"),
            "boolean",
        ),
        ("Greek letters", "lower('ΣΙΓΜΑ')", Some("σιγμα"), "varchar"),
        ("Cyrillic letters", "lower('ПРИВЕТ')", Some("привет"), "varchar"),
        (
            "a letter whose upper case is two letters",
            "upper('ß')",
            Some("SS"),
            "varchar",
        ),
        (
            "letters beside unmapped characters",
            "upper('türkçe-1')",
            Some("TÜRKÇE-1"),
            "varchar",
        ),
    ];

    each_reading(&router, &rows).await;

    // Over a CATALOGUED column, so the mapping holds for stored values too.
    let stored = read_of(
        &router,
        "the mappings over a catalogued column",
        &format!(
            "SELECT lower(name) AS folded, upper(lower(name)) = name AS same \
             FROM `{DATABASE}`.`{TABLE}` WHERE amount = 10"
        ),
    )
    .await;
    assert_eq!(
        stored.rows,
        vec![vec![Some("äéö".to_string()), Some("true".to_string())]],
        "case the mappings over a catalogued column: got {:?}",
        stored.rows
    );
}
