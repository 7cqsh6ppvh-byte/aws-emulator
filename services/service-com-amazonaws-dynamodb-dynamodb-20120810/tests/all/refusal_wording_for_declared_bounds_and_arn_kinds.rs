// SPDX-License-Identifier: CC0-1.0

//! How this service WORDS the refusal of a value its own rules turn down: which envelope a
//! constraint clause carries, how much of the rejected value it quotes, and the fixed
//! sentence an ARN-addressed member states.
//!
//! Five rules are pinned here, each over a TABLE spanning what it generalises over rather
//! than over one recorded request:
//!
//! * a value outside an ENUMERATED member's set is refused `ValidationException` with the
//!   clause naming the member path and the rejected value inside the
//!   `<N> validation error(s) detected: ` envelope that counts it, over the admissible set
//!   this service publishes for that member — never a value the API does not accept. The rows
//!   vary the operation, the member, how deep in the request it sits and the form of the
//!   rejected value; the boundary is the legacy combining member of a READ, which is recorded
//!   stating its clause bare;
//! * a clause quotes the value that broke the bound AS THE REQUEST CARRIED IT, however long
//!   that value was. The rows vary the member and its declared maximum, from 255 characters
//!   to the widest the model declares, and each is driven one character past its own bound;
//! * a member the model declares at most 1024 characters wide because it accepts a table's
//!   ARN as well as its name is refused past that bound BY that bound, and not by the form a
//!   bare table name takes;
//! * a member that takes ONE KIND of ARN (a backup's, an export's, an import's) is refused
//!   with the fixed sentence naming that kind, whatever is wrong with the value and whichever
//!   end of the member's declared bounds it fell outside, with nothing of the value echoed;
//! * the TAGGING surface's `ResourceArn` is refused by the ARN rule it broke: a value that is
//!   no ARN at all by the prefix rule, and one that is an ARN naming no addressable DynamoDB
//!   resource by that rule, each naming the value as the request sent it.
//!
//! Everything is driven over the wire, so nothing is asserted that a client could not
//! observe.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::emulator::{call, emulator, error_code, message, REGION};
use crate::table_items::create_active_table;

/// The table the rows address, active before any row runs so no row is answered by a missing
/// table instead of by the rule under test.
const TABLE: &str = "RefusalWording";

/// The account every ARN this emulator mints carries.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The envelope that COUNTS the clauses of one refusal.
const ENVELOPE: &str = "1 validation error detected: ";

/// An emulator holding [`TABLE`], keyed on `pk` and `sk` so a row may declare a local index
/// over it, with `vec` defined for a vector index.
async fn seeded() -> MultiServiceRouter {
    let router = emulator();
    create_active_table(
        &router,
        TABLE,
        &[("pk", "HASH", "S"), ("sk", "RANGE", "S")],
    )
    .await;
    router
}

/// Drive `operation`, require 400 `ValidationException`, and answer the message it carries.
async fn refusal(router: &MultiServiceRouter, case: &str, operation: &str, body: Value) -> String {
    let (status, answered) = call(router, operation, body).await;
    assert_eq!(
        (status, error_code(&answered).as_str()),
        (400, "ValidationException"),
        "case {case:?} ({operation}): expected 400 ValidationException, got {status} with \
         {answered}"
    );
    message(&answered)
}

/// A `CreateTable` body for a table keyed on `pk` and `sk`, with `extra` merged in.
fn create_body(name: &str, extra: Value) -> Value {
    let mut body = json!({
        "TableName": name,
        "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"},
                      {"AttributeName": "sk", "KeyType": "RANGE"}],
        "AttributeDefinitions": [
            {"AttributeName": "pk", "AttributeType": "S"},
            {"AttributeName": "sk", "AttributeType": "S"},
            {"AttributeName": "vec", "AttributeType": "B"},
        ],
        "BillingMode": "PAY_PER_REQUEST",
    });
    if let Some(members) = extra.as_object() {
        for (member, value) in members {
            body[member] = value.clone();
        }
    }
    body
}

/// The clause a value outside an enumerated member's set earns: the member path, the value
/// and the set the model declares, in the order it declares it.
fn enum_clause(value: &str, path: &str, declared: &[&str]) -> String {
    format!(
        "Value '{value}' at '{path}' failed to satisfy constraint: Member must satisfy enum \
         value set: [{}]",
        declared.join(", ")
    )
}

/// The sets the rows below state, each read off the member's own enum:
/// `ConditionalOperator` (`smithy_query(query="shape",
/// shape="com.amazonaws.dynamodb#ConditionalOperator")` gives `AND OR`), stated in its
/// declared order.
const CONDITIONAL_OPERATOR: &[&str] = &["AND", "OR"];

/// The set an index declaration's projection type states, which this service publishes in an
/// order of its own: the model declares `ALL KEYS_ONLY INCLUDE`
/// (`smithy_query(query="shape", shape="com.amazonaws.dynamodb#ProjectionType")`).
const PROJECTION_TYPE: &[&str] = &["ALL", "INCLUDE", "KEYS_ONLY"];

/// The set a vector index's distance function states, which this service publishes in an
/// order of its own: the model declares `COSINE DOT_PRODUCT EUCLIDEAN`
/// (`smithy_query(query="shape", shape="com.amazonaws.dynamodb#VectorDistanceFunction")`).
const DISTANCE_FUNCTION: &[&str] = &["DOT_PRODUCT", "COSINE", "EUCLIDEAN"];

#[tokio::test]
async fn an_enumerated_member_outside_its_set_is_counted_in_the_envelope() {
    let router = seeded().await;

    // Each row: the case, the operation, the request, and the clause the envelope counts.
    // The rows vary the member, the operation that carries it, how deep in the request it
    // sits (an input's own member, a member of one element of a list, a member of a
    // structure nested inside such an element) and the FORM of the rejected value (a
    // declared value in the wrong case, a misspelling, a value of another enum, a value of
    // no enum at all).
    let rows: Vec<(&str, &str, Value, String)> = vec![
        (
            "the combining member of a single-item delete, lower-cased",
            "DeleteItem",
            json!({"TableName": TABLE, "Key": {"pk": {"S": "a"}, "sk": {"S": "b"}},
                   "ConditionalOperator": "and",
                   "Expected": {"a": {"Exists": false}, "b": {"Exists": false}}}),
            enum_clause("and", "conditionalOperator", CONDITIONAL_OPERATOR),
        ),
        (
            "the combining member of a single-item delete, a value of no enum",
            "DeleteItem",
            json!({"TableName": TABLE, "Key": {"pk": {"S": "a"}, "sk": {"S": "b"}},
                   "ConditionalOperator": "XOR",
                   "Expected": {"a": {"Exists": false}, "b": {"Exists": false}}}),
            enum_clause("XOR", "conditionalOperator", CONDITIONAL_OPERATOR),
        ),
        (
            "the projection type of a LOCAL index declaration",
            "CreateTable",
            create_body(
                "LsiProjectionType",
                json!({"LocalSecondaryIndexes": [{
                    "IndexName": "by-sk",
                    "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"},
                                  {"AttributeName": "sk", "KeyType": "RANGE"}],
                    "Projection": {"ProjectionType": "KEYS"},
                }]}),
            ),
            enum_clause(
                "KEYS",
                "localSecondaryIndexes.1.member.projection.projectionType",
                PROJECTION_TYPE,
            ),
        ),
        (
            "the projection type of the SECOND global index declaration",
            "CreateTable",
            create_body(
                "GsiProjectionType",
                json!({"GlobalSecondaryIndexes": [
                    {"IndexName": "by-sk",
                     "KeySchema": [{"AttributeName": "sk", "KeyType": "HASH"}],
                     "Projection": {"ProjectionType": "KEYS_ONLY"}},
                    {"IndexName": "by-pk",
                     "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}],
                     "Projection": {"ProjectionType": "all"}},
                ]}),
            ),
            enum_clause(
                "all",
                "globalSecondaryIndexes.2.member.projection.projectionType",
                PROJECTION_TYPE,
            ),
        ),
        (
            "the projection type of a global index UPDATE",
            "UpdateTable",
            json!({"TableName": TABLE, "GlobalSecondaryIndexUpdates": [{"Create": {
                "IndexName": "by-sk",
                "KeySchema": [{"AttributeName": "sk", "KeyType": "HASH"}],
                "Projection": {"ProjectionType": "EVERYTHING"},
            }}]}),
            enum_clause(
                "EVERYTHING",
                "globalSecondaryIndexUpdates.1.member.create.projection.projectionType",
                PROJECTION_TYPE,
            ),
        ),
        (
            "the distance function of a vector index declaration",
            "CreateTable",
            create_body(
                "VectorDistanceFunction",
                json!({"VectorIndexes": [{
                    "IndexName": "by-vec",
                    "VectorAttribute": {"AttributeName": "vec"},
                    "Dimensions": 4,
                    "DistanceFunction": "MANHATTAN",
                    "Projection": {"ProjectionType": "ALL"},
                }]}),
            ),
            enum_clause(
                "MANHATTAN",
                "vectorIndexes.1.member.distanceFunction",
                DISTANCE_FUNCTION,
            ),
        ),
        (
            "the distance function of a vector index UPDATE",
            "UpdateTable",
            json!({"TableName": TABLE, "VectorIndexUpdates": [{"Create": {
                "IndexName": "by-vec",
                "VectorAttribute": {"AttributeName": "vec"},
                "Dimensions": 4,
                "DistanceFunction": "MANHATTAN",
                "Projection": {"ProjectionType": "ALL"},
            }}]}),
            enum_clause(
                "MANHATTAN",
                "vectorIndexUpdates.1.member.create.distanceFunction",
                DISTANCE_FUNCTION,
            ),
        ),
        (
            "the distance function of the SECOND vector index of a declaration",
            "CreateTable",
            create_body(
                "SecondVectorDistanceFunction",
                json!({"VectorIndexes": [
                    {"IndexName": "by-vec",
                     "VectorAttribute": {"AttributeName": "vec"},
                     "Dimensions": 4,
                     "DistanceFunction": "COSINE",
                     "Projection": {"ProjectionType": "ALL"}},
                    {"IndexName": "by-vec-too",
                     "VectorAttribute": {"AttributeName": "vec"},
                     "Dimensions": 4,
                     "DistanceFunction": "cosine",
                     "Projection": {"ProjectionType": "ALL"}},
                ]}),
            ),
            enum_clause(
                "cosine",
                "vectorIndexes.2.member.distanceFunction",
                DISTANCE_FUNCTION,
            ),
        ),
    ];

    for (case, operation, request, clause) in rows {
        let stated = refusal(&router, case, operation, request).await;
        let expected = format!("{ENVELOPE}{clause}");
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

#[tokio::test]
async fn the_read_that_states_its_combining_member_bare_is_the_boundary() {
    let router = seeded().await;

    // The BOUNDARY of the rule above: the legacy members a READ narrows its result with are
    // the ones recorded stating their clause outside the counting envelope, so the envelope
    // is visible as a difference rather than asserted nowhere. The set is the same one the
    // enveloped rows state.
    let rows: Vec<(&str, &str, Value)> = vec![
        (
            "a table walk's combining member",
            "Scan",
            json!({"TableName": TABLE, "ConditionalOperator": "and", "ScanFilter": {
                "a": {"ComparisonOperator": "EQ", "AttributeValueList": [{"S": "x"}]},
                "b": {"ComparisonOperator": "EQ", "AttributeValueList": [{"S": "y"}]},
            }}),
        ),
        (
            "a keyed read's combining member",
            "Query",
            json!({"TableName": TABLE, "ConditionalOperator": "and",
                   "KeyConditions": {"pk": {"ComparisonOperator": "EQ",
                                            "AttributeValueList": [{"S": "x"}]}},
                   "QueryFilter": {
                       "a": {"ComparisonOperator": "EQ", "AttributeValueList": [{"S": "x"}]},
                       "b": {"ComparisonOperator": "EQ", "AttributeValueList": [{"S": "y"}]},
                   }}),
        ),
    ];

    let expected = format!(
        "Failed to satisfy constraint: Member must satisfy enum value set: [{}]",
        CONDITIONAL_OPERATOR.join(", ")
    );
    for (case, operation, request) in rows {
        let stated = refusal(&router, case, operation, request).await;
        assert_eq!(
            stated, expected,
            "case {case:?}: expected the clause alone, got {stated:?}"
        );
    }
}

/// One row of the whole-value table: the case, the operation, the member's declared
/// maximum, the member path the clause names, and how a request carrying that member is
/// built.
type QuotedRow = (&'static str, &'static str, usize, &'static str, fn(&str) -> Value);

/// One row of the table-naming table: the case, the operation, and how a request carrying
/// the member is built.
type TableNamingRow = (&'static str, &'static str, fn(&str) -> Value);

/// The requirement phrase a value past a `@length` maximum breaks.
fn max_length(max: usize) -> String {
    format!("Member must have length less than or equal to {max}")
}

#[tokio::test]
async fn a_clause_quotes_the_whole_value_the_request_carried() {
    let router = seeded().await;

    // Each row: the case, the operation, the member's declared maximum, the member path the
    // clause names, and a request carrying that member one character PAST its maximum. The
    // maxima are the model's own (`smithy_query(query="operation",
    // operation="CreateBackup,ExecuteStatement,ListTables")`: `CreateBackup$BackupName`
    // targets `BackupName` @length 3..255, `CreateBackup$TableName` targets `TableArn`
    // @length 1..1024, `ExecuteStatement$NextToken` targets `PartiQLNextToken` @length
    // 1..32768, `ListTables$ExclusiveStartTableName` targets `TableName` @length 3..255),
    // and they span three orders of magnitude, from a short name to the widest string
    // member this model declares.
    let rows: Vec<QuotedRow> = vec![
        (
            "a backup's name",
            "CreateBackup",
            255,
            "backupName",
            |value| json!({"TableName": TABLE, "BackupName": value}),
        ),
        (
            "a backup's table-naming member",
            "CreateBackup",
            1024,
            "tableName",
            |value| json!({"TableName": value, "BackupName": "a-backup-name"}),
        ),
        (
            "a listing's start key",
            "ListTables",
            255,
            "exclusiveStartTableName",
            |value| json!({"ExclusiveStartTableName": value}),
        ),
        (
            "a statement's page cursor",
            "ExecuteStatement",
            32768,
            "nextToken",
            |value| json!({"Statement": format!("SELECT * FROM \"{TABLE}\""), "NextToken": value}),
        ),
    ];

    for (case, operation, max, path, request) in rows {
        // One character past the maximum, spelled with characters every one of these members
        // admits, so the clause the value earns is the maximum's and nothing else.
        let past = "a".repeat(max + 1);
        let stated = refusal(&router, case, operation, request(&past)).await;
        let expected = format!(
            "{ENVELOPE}Value '{past}' at '{path}' failed to satisfy constraint: {}",
            max_length(max)
        );
        assert_eq!(
            stated.len(),
            expected.len(),
            "case {case:?}: expected a message of {} bytes quoting the whole {} -character \
             value, got one of {} bytes: {stated:?}",
            expected.len(),
            past.len(),
            stated.len()
        );
        assert_eq!(
            stated, expected,
            "case {case:?}: expected the whole submitted value quoted, got {stated:?}"
        );

        // AT the maximum the value is inside the bound, so no clause states that maximum:
        // the rule under test is the one about the value PAST it.
        let at = "a".repeat(max);
        let (status, answered) = call(&router, operation, request(&at)).await;
        assert!(
            !message(&answered).contains(&max_length(max)),
            "case {case:?}: a value AT the declared maximum is inside it, got {status} with \
             {answered}"
        );
    }
}

#[tokio::test]
async fn a_table_naming_member_past_its_declared_bound_is_refused_by_that_bound() {
    let router = seeded().await;

    // The member accepts a table's NAME or its ARN, so the model declares it 1024 characters
    // wide (`smithy_query(query="operation", operation="DeleteTable")` gives `TableName`
    // targeting `TableArn` @length 1..1024) while a bare NAME may carry at most 255. A value
    // past the member's own maximum is refused by THAT bound — the clause a caller has to
    // correct names the parameter's width — and not by the form a bare name takes.
    //
    // The rows vary the operation and the SPELLING the over-long value takes: an ARN of this
    // endpoint padded past the bound, and a bare name of the same length.
    let prefix = format!("arn:aws:dynamodb:{REGION}:{ACCOUNT}:table/");
    let rows: Vec<TableNamingRow> = vec![
        ("a table deletion", "DeleteTable", |value| {
            json!({"TableName": value})
        }),
        ("a table description", "DescribeTable", |value| {
            json!({"TableName": value})
        }),
        ("a continuous-backup read", "DescribeContinuousBackups", |value| {
            json!({"TableName": value})
        }),
    ];
    let spellings: Vec<(&str, String)> = vec![
        (
            "an ARN padded past the bound",
            format!("{prefix}{}", "q".repeat(1025 - prefix.len())),
        ),
        ("a bare name past the bound", "n".repeat(1025)),
    ];

    for (case, operation, request) in rows {
        for (spelling, value) in &spellings {
            let case = format!("{case}, {spelling}");
            let stated = refusal(&router, &case, operation, request(value)).await;
            let expected = format!(
                "{ENVELOPE}Value '{value}' at 'tableName' failed to satisfy constraint: {}",
                max_length(1024)
            );
            assert_eq!(
                stated, expected,
                "case {case:?}: expected the member's own bound, got {stated:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_member_that_takes_one_kind_of_arn_states_that_kind() {
    let router = seeded().await;

    // Each group: the operation, the member it addresses its resource by, that member's
    // declared length bounds, and the fixed sentence its refusal states. The sentences are
    // the family this service words for the three single-kind ARN members
    // (`smithy_query(query="operation", operation="DescribeBackup,DescribeExport,\
    // DescribeImport")`: `BackupArn` @length 37..1024, `ExportArn` @length 37..1024,
    // `ImportArn` @length 37..1024).
    let groups: Vec<(&str, &str, (usize, usize), &str)> = vec![
        ("DescribeBackup", "BackupArn", (37, 1024), "Invalid Backup ARN"),
        ("DescribeExport", "ExportArn", (37, 1024), "Invalid Export ARN"),
        ("DescribeImport", "ImportArn", (37, 1024), "Invalid Import ARN"),
    ];

    for (operation, member, (min, max), sentence) in groups {
        // The rows vary HOW the value fails: outside each end of the declared bounds, an ARN
        // of another service, an ARN of another Region, and an ARN naming a resource of
        // another kind. Every one of them is the same fixed sentence, with nothing echoed.
        let other_kind = format!("arn:aws:dynamodb:{REGION}:{ACCOUNT}:table/{TABLE}/widget/01-ab");
        let other_service = format!("arn:aws:s3:{REGION}:{ACCOUNT}:table/{TABLE}/widget/01-ab");
        let other_region = format!("arn:aws:dynamodb:eu-west-1:{ACCOUNT}:table/{TABLE}/widget/01-ab");
        let values: Vec<(&str, String)> = vec![
            ("one below the declared minimum", "x".repeat(min - 1)),
            ("one past the declared maximum", "x".repeat(max + 1)),
            ("an ARN of another service", other_service),
            ("an ARN of another Region", other_region),
            ("an ARN naming another resource kind", other_kind),
        ];
        for (case, value) in values {
            let case = format!("{operation}: {case}");
            let stated = refusal(&router, &case, operation, json!({member: value})).await;
            assert_eq!(
                stated, sentence,
                "case {case:?}: expected the ARN kind's own sentence, got {stated:?}"
            );
        }
    }
}

#[tokio::test]
async fn the_tagging_surfaces_resource_arn_is_refused_by_the_arn_rule_it_broke() {
    let router = seeded().await;

    // The rule a value broke decides the sentence: a value that is no ARN at all is told
    // what every ARN begins with, and a value that IS an ARN but names no DynamoDB resource
    // this surface can address is told that. Both name the value as the request sent it.
    let not_an_arn = |value: &str| {
        format!("One or more parameter values were invalid: ARNs must start with 'arn:': {value}")
    };
    let not_a_resource_arn = |value: &str| {
        format!(
            "One or more parameter values were invalid: Provided Arn is not a DynamoDB \
             resource arn: {value}"
        )
    };

    // The member is declared 1283 characters wide (`smithy_query(query="operation",
    // operation="ListTagsOfResource")` gives `ResourceArn` targeting `ResourceArnString`
    // @length 1..1283), so the rows pad a real table ARN to that maximum and one past it as
    // well as varying the ways a shorter value can fail.
    let real = format!("arn:aws:dynamodb:{REGION}:{ACCOUNT}:table/{TABLE}");
    let at_maximum = format!("{real}{}", "z".repeat(1283 - real.len()));
    let rows: Vec<(&str, String, String)> = vec![
        ("no value at all", String::new(), not_an_arn("")),
        (
            "a bare table name",
            TABLE.to_string(),
            not_an_arn(TABLE),
        ),
        (
            "an ARN of another service",
            format!("arn:aws:sqs:{REGION}:{ACCOUNT}:{TABLE}"),
            not_a_resource_arn(&format!("arn:aws:sqs:{REGION}:{ACCOUNT}:{TABLE}")),
        ),
        (
            "an index sub-resource ARN",
            format!("{real}/index/by-sk"),
            not_a_resource_arn(&format!("{real}/index/by-sk")),
        ),
        (
            "padded to the declared maximum",
            at_maximum.clone(),
            not_a_resource_arn(&at_maximum),
        ),
        (
            "padded one past the declared maximum",
            format!("{at_maximum}z"),
            not_a_resource_arn(&format!("{at_maximum}z")),
        ),
    ];

    for (case, value, expected) in rows {
        for (operation, body) in [
            (
                "TagResource",
                json!({"ResourceArn": value, "Tags": [{"Key": "env", "Value": "prod"}]}),
            ),
            (
                "UntagResource",
                json!({"ResourceArn": value, "TagKeys": ["env"]}),
            ),
            ("ListTagsOfResource", json!({"ResourceArn": value})),
        ] {
            let case = format!("{case} ({operation})");
            let stated = refusal(&router, &case, operation, body).await;
            assert_eq!(
                stated, expected,
                "case {case:?}: expected the ARN rule's sentence, got {stated:?}"
            );
        }
    }
}

#[tokio::test]
async fn an_update_operand_outside_its_operators_domain_names_the_type_and_the_set() {
    let router = seeded().await;

    // Each row: the case, the operator the expression wrote, the operand it was given, the
    // type name the clause states and the type set it names. The type is spelled in upper
    // case, and the set named is the ADD-operand domain for a type that belongs to it
    // (a number, a string) whichever operator refused the operand ("The ADD action only
    // supports Number and set data types", "The DELETE action only supports set data types"
    // — the `UpdateItem$UpdateExpression` doc).
    let rows: Vec<(&str, &str, Value, &str, &str)> = vec![
        (
            "a DELETE given a string",
            "DELETE",
            json!({"S": "brass"}),
            "STRING",
            "ALLOWED_FOR_ADD_OPERAND",
        ),
        (
            "a DELETE given a number",
            "DELETE",
            json!({"N": "4"}),
            "NUMBER",
            "ALLOWED_FOR_ADD_OPERAND",
        ),
        (
            "a DELETE given a list",
            "DELETE",
            json!({"L": [{"S": "brass"}]}),
            "LIST",
            "ALLOWED_FOR_DELETE_OPERAND",
        ),
        (
            "a DELETE given a map",
            "DELETE",
            json!({"M": {"a": {"S": "b"}}}),
            "MAP",
            "ALLOWED_FOR_DELETE_OPERAND",
        ),
        (
            "a DELETE given a boolean",
            "DELETE",
            json!({"BOOL": true}),
            "BOOL",
            "ALLOWED_FOR_DELETE_OPERAND",
        ),
        (
            "an ADD given a string",
            "ADD",
            json!({"S": "brass"}),
            "STRING",
            "ALLOWED_FOR_ADD_OPERAND",
        ),
        (
            "an ADD given a list",
            "ADD",
            json!({"L": [{"S": "brass"}]}),
            "LIST",
            "ALLOWED_FOR_ADD_OPERAND",
        ),
        (
            "an ADD given a null",
            "ADD",
            json!({"NULL": true}),
            "NULL",
            "ALLOWED_FOR_ADD_OPERAND",
        ),
    ];

    for (case, operator, operand, operand_type, type_set) in rows {
        let stated = refusal(
            &router,
            case,
            "UpdateItem",
            json!({"TableName": TABLE, "Key": {"pk": {"S": "a"}, "sk": {"S": "b"}},
                   "UpdateExpression": format!("{operator} finishes :operand"),
                   "ExpressionAttributeValues": {":operand": operand}}),
        )
        .await;
        let expected = format!(
            "{ENVELOPE}Invalid UpdateExpression: Incorrect operand type for operator or \
             function; operator: {operator}, operand type: {operand_type}, typeSet: {type_set}"
        );
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

#[tokio::test]
async fn a_transactional_clause_counts_the_slot_it_names_from_zero() {
    let router = seeded().await;

    // A clause about a member of one entry of a transaction's action list names that entry
    // by its INDEX in the list the request sent, so the first entry is 0. The rows vary the
    // action the entry states and the position it stands at, with one list of three entries
    // so the index is read rather than guessed from a single-entry list.
    let over_long = "q".repeat(1025);
    let key = json!({"pk": {"S": "a"}, "sk": {"S": "b"}});
    let served = |action: &str| match action {
        "Put" => json!({"Put": {"TableName": TABLE, "Item": key.clone()}}),
        "Delete" => json!({"Delete": {"TableName": TABLE, "Key": key.clone()}}),
        "ConditionCheck" => json!({"ConditionCheck": {
            "TableName": TABLE, "Key": key.clone(), "ConditionExpression": "attribute_exists(pk)"}}),
        _ => json!({"Update": {"TableName": TABLE, "Key": key.clone(),
                               "UpdateExpression": "SET a = :v",
                               "ExpressionAttributeValues": {":v": {"S": "x"}}}}),
    };
    let refused = |action: &str| match action {
        "Put" => json!({"Put": {"TableName": over_long.clone(), "Item": key.clone()}}),
        "Delete" => json!({"Delete": {"TableName": over_long.clone(), "Key": key.clone()}}),
        "ConditionCheck" => json!({"ConditionCheck": {
            "TableName": over_long.clone(), "Key": key.clone(),
            "ConditionExpression": "attribute_exists(pk)"}}),
        _ => json!({"Update": {"TableName": over_long.clone(), "Key": key.clone(),
                               "UpdateExpression": "SET a = :v",
                               "ExpressionAttributeValues": {":v": {"S": "x"}}}}),
    };

    // (the action the refused entry states, the index it stands at, how many entries the
    // list holds).
    let rows: [(&str, usize, usize); 5] = [
        ("Update", 0, 1),
        ("Update", 2, 3),
        ("Put", 0, 2),
        ("Delete", 1, 2),
        ("ConditionCheck", 1, 3),
    ];

    for (action, index, entries) in rows {
        let items: Vec<Value> = (0..entries)
            .map(|at| {
                if at == index {
                    refused(action)
                } else {
                    served("Update")
                }
            })
            .collect();
        let case = format!("a {action} at slot {index} of {entries}");
        let stated = refusal(
            &router,
            &case,
            "TransactWriteItems",
            json!({"TransactItems": items}),
        )
        .await;
        let expected = format!(
            "{ENVELOPE}Value at 'TransactItems.{index}.member.{action}.TableName' failed to \
             satisfy constraint: {}",
            max_length(1024)
        );
        assert_eq!(
            stated, expected,
            "case {case:?}: expected the slot counted from zero, got {stated:?}"
        );
    }
}

#[tokio::test]
async fn an_index_name_outside_its_bounds_states_the_insights_surfaces_own_sentence() {
    let router = seeded().await;

    // The key-access-insights surface resolves the `IndexName` it addresses an index by
    // through a check of its own, which states ONE sentence for both ends of the bound the
    // model declares (`smithy_query(query="operation",
    // operation="DescribeContributorInsights")` gives `IndexName` @length 3..255): the
    // limits as declared, with no envelope, no member path and nothing echoed.
    let expected = "IndexName must be at least 3 characters long and at most 255 characters long";
    let rows: Vec<(&str, String)> = vec![
        ("the empty name", String::new()),
        ("one character", "x".to_string()),
        ("one below the declared minimum", "xx".to_string()),
        ("one past the declared maximum", "x".repeat(256)),
        ("far past the declared maximum", "x".repeat(1000)),
    ];

    for (case, value) in rows {
        let stated = refusal(
            &router,
            case,
            "DescribeContributorInsights",
            json!({"TableName": TABLE, "IndexName": value}),
        )
        .await;
        assert_eq!(
            stated, expected,
            "case {case:?}: expected the surface's own sentence, got {stated:?}"
        );
    }

    // Each published bound is INSIDE the range, so a name of exactly that length is read as
    // a name: what answers it is the index being absent from the table, not the bound.
    for (case, value) in [("the declared minimum", "x".repeat(3)), ("the declared maximum", "x".repeat(255))] {
        let (status, answered) = call(
            &router,
            "DescribeContributorInsights",
            json!({"TableName": TABLE, "IndexName": value}),
        )
        .await;
        assert_eq!(
            (status, error_code(&answered).as_str()),
            (400, "ResourceNotFoundException"),
            "case {case:?}: a name inside the bound names an index, got {status} with {answered}"
        );
    }
}
