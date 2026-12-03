// SPDX-License-Identifier: CC0-1.0

//! What an Entity Resolution ID mapping job's RUN is: the records it reads, the source
//! records it resolves to target records, the ID mapping table it writes and the metrics
//! it reports.
//!
//! RULE ONE — a rule-based ID mapping job RUNS. `StartIdMappingJob` mints the modelled
//! `jobId`, persists the job against the workflow it runs and answers the `jobType` it
//! runs with; the run reads the records of every `SOURCE` and `TARGET` input source's AWS
//! Glue table out of that table's Amazon S3 location, resolves each source record to the
//! target record the FIRST of the workflow's rules that reaches one maps it to — "the
//! `TARGET` contains a configuration of `targetId` which all `sourceIds` will resolve
//! to" — writes those mappings as the ID mapping table under the job's own
//! `outputS3Path` or the workflow's, and reports `SUCCEEDED` with
//! `IdMappingJobMetrics` counting the rows it read, the rows it could not read as
//! records, and the records taking part in the table. `GetIdMappingJob` reads that same
//! job back.
//!
//! RULE TWO — the `jobType` decides what the run processes and what the workflow keeps:
//! `INCREMENTAL` ("only new or changed data \[…\] since the last job run") adds to the
//! stored table and writes only what is new, `BATCH` ("all data \[…\] regardless of
//! previous job runs") replaces it and writes the whole table, and `DELETE_ONLY` ("only
//! deletion requests from BatchDeleteUniqueIds" — which are recorded against a MATCHING
//! workflow, so an ID mapping workflow holds none) processes no record and writes no
//! object. A start that names no type runs with the default the WORKFLOW's own
//! configuration decides: `INCREMENTAL` when it was created with an
//! `incrementalRunConfig`, else `BATCH`.
//!
//! RULE THREE — there is no success for work that produced nothing, and no job for a
//! workflow that does not exist: a workflow this emulator does not map fails its job with
//! the reason as the modelled `ErrorDetails$errorMessage` and writes no object, and a
//! `workflowName` naming no ID mapping workflow is refused with
//! `ResourceNotFoundException` before anything is minted.
//!
//! Only a cross-service suite can pin that: the job belongs to Entity Resolution, every
//! input table to the AWS Glue Data Catalog and every object to Amazon S3, all three over
//! ONE engine exactly as `core/router/src/lib.rs` mounts them. Nothing here writes into a
//! store to arrange what it asserts — the bucket comes from `CreateBucket`, the
//! catalogued tables from `CreateDatabase` and `CreateTable`, the input objects from
//! `PutObject`, the schemas, namespaces and workflows from their own creates, and every
//! reading of the written table goes through `ListObjectsV2` and `GetObject`.
//!
//! The rows span what the rules generalise over: how many rules a workflow declares and
//! which one reaches a target, how many source records one target record may take
//! (`recordMatchingModel`), whether the input sources are named as Glue tables or as the
//! ID namespaces that hold them, whether a row can be read as a record of its table at
//! all, where the run writes (the job's own output source or the workflow's), and which
//! `jobType` the run uses.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every call below is signed for, and the one every ARN below is scoped to.
const REGION: &str = "us-east-1";

/// The bucket every row's input tables live in and every run writes its table under.
const BUCKET: &str = "entityresolution-id-mapping";

/// The AWS Glue database every input table is catalogued in.
const DATABASE: &str = "crm";

/// How long a phase waits for the condition it is about — a job reporting a terminal
/// status. Generous on purpose: nothing here asserts how long anything took, so this is
/// only the point at which waiting is called a failure.
const PHASE_DEADLINE: Duration = Duration::from_secs(120);

/// How long each look waits before looking again.
const LOOK_AGAIN: Duration = Duration::from_millis(25);

/// The object name every input table is staged as under its location: one part of the
/// comma-separated table a run reads.
const INPUT_OBJECT_NAME: &str = "part-00000.csv";

/// What the name of the object ONE run writes its table as opens with: the ordinal of the
/// partition the part holds.
const OUTPUT_PART_PREFIX: &str = "part-00000-";

/// What that name closes with: the counter of the file within its partition, then the
/// extension of the format the table is written in. Between the two sits the id of the
/// WRITE that produced the part, which is the only part of the name that varies.
const OUTPUT_PART_SUFFIX: &str = "-c000.csv";

/// What a dispatched request answered.
#[derive(Debug)]
struct Answer {
    status: u16,
    /// `x-amzn-errortype`, which is where a `restJson1` error names its shape.
    error_code: Option<String>,
    body: Value,
    bytes: Vec<u8>,
}

impl Answer {
    /// A top-level string member, or `""` when the body carries none.
    fn text(&self, member: &str) -> String {
        self.body
            .get(member)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    /// One member of the answer's `metrics`, or `None` when it carries none.
    fn metric(&self, member: &str) -> Option<i64> {
        self.body
            .get("metrics")
            .and_then(|metrics| metrics.get(member))
            .and_then(Value::as_i64)
    }

    /// The answer's body as text, for a message naming what came back.
    fn raw(&self) -> String {
        String::from_utf8_lossy(&self.bytes).to_string()
    }
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name` — the
/// routing key the router claims a request by. Nothing here is a credential: this router
/// runs with request authentication off, so no signature is verified.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One request to the service `signing_name` serves.
async fn send(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Vec<u8>,
) -> Answer {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("authorization", authorization(signing_name));
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder
        .body(bytes::Bytes::from(body))
        .expect("a well-formed request");
    let (parts, body) = router.dispatch(request).await.into_parts();
    let error_code = parts
        .headers
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let bytes = body.to_vec();
    let parsed = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    Answer {
        status: parts.status.as_u16(),
        error_code,
        body: parsed,
        bytes,
    }
}

/// One path-style Amazon S3 request.
async fn s3(router: &MultiServiceRouter, method: &str, path: &str, body: Vec<u8>) -> Answer {
    send(router, "s3", method, path, &[], body).await
}

/// One AWS Glue operation over its `awsJson1_1` wire.
async fn glue(router: &MultiServiceRouter, operation: &str, body: Value) -> Answer {
    send(
        router,
        "glue",
        "POST",
        "/",
        &[
            ("content-type", "application/x-amz-json-1.1"),
            ("x-amz-target", &format!("AWSGlue.{operation}")),
        ],
        body.to_string().into_bytes(),
    )
    .await
}

/// One Entity Resolution operation over its `restJson1` wire.
async fn entityresolution(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Answer {
    let payload = body.map_or_else(Vec::new, |value| value.to_string().into_bytes());
    send(
        router,
        "entityresolution",
        method,
        path,
        &[("content-type", "application/json")],
        payload,
    )
    .await
}

/// The emulator the suite drives: the three services the flow spans, on ONE engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_entityresolution_awsveniceservice::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_glue_awsglue::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        engine,
    ));
    router
}

/// The AWS Glue table ARN an `inputSourceARN` carries for `table`
/// (`smithy_query(query="shape",shape="IdMappingWorkflowInputSource")` admits
/// `^arn:…:glue:<region>:<account>:table/<database>/<table>$`).
fn glue_table_arn(table: &str) -> String {
    format!(
        "arn:aws:glue:{REGION}:{}:table/{DATABASE}/{table}",
        engine::emulator_account_id()
    )
}

/// The role every workflow and namespace below is created with.
fn role_arn() -> String {
    format!(
        "arn:aws:iam::{}:role/entityresolution-id-mapping",
        engine::emulator_account_id()
    )
}

/// Create `BUCKET`.
async fn given_bucket(router: &MultiServiceRouter) {
    let answer = s3(router, "PUT", &format!("/{BUCKET}"), Vec::new()).await;
    assert_eq!(
        answer.status,
        200,
        "setup: the bucket must be created, got {} {}",
        answer.status,
        answer.raw()
    );
}

/// Create the one AWS Glue database every input table is catalogued in.
async fn given_database(router: &MultiServiceRouter) {
    let answer = glue(
        router,
        "CreateDatabase",
        json!({ "DatabaseInput": { "Name": DATABASE } }),
    )
    .await;
    assert_eq!(
        answer.status,
        200,
        "setup: the Glue database must be created, got {} {}",
        answer.status,
        answer.raw()
    );
}

/// Stage one object and catalogue the table whose location holds it.
async fn given_table(router: &MultiServiceRouter, table: &str, prefix: &str, csv: &str) {
    let staged = s3(
        router,
        "PUT",
        &format!("/{BUCKET}/{prefix}{INPUT_OBJECT_NAME}"),
        csv.as_bytes().to_vec(),
    )
    .await;
    assert_eq!(
        staged.status,
        200,
        "setup: the object of {table} must be stored, got {} {}",
        staged.status,
        staged.raw()
    );
    let catalogued = glue(
        router,
        "CreateTable",
        json!({
            "DatabaseName": DATABASE,
            "TableInput": {
                "Name": table,
                "TableType": "EXTERNAL_TABLE",
                "StorageDescriptor": {
                    "Location": format!("s3://{BUCKET}/{prefix}"),
                    "Columns": [
                        { "Name": "id", "Type": "string" },
                        { "Name": "email", "Type": "string" },
                        { "Name": "phone", "Type": "string" },
                    ],
                },
            },
        }),
    )
    .await;
    assert_eq!(
        catalogued.status,
        200,
        "setup: the Glue table {table} must be created, got {} {}",
        catalogued.status,
        catalogued.raw()
    );
}

/// `POST /schemas` — one schema mapping: `id` identifies a record and `email` and
/// `phone` are each their own matching key.
async fn given_schema(router: &MultiServiceRouter, schema: &str) {
    let answer = entityresolution(
        router,
        "POST",
        "/schemas",
        Some(json!({
            "schemaName": schema,
            "mappedInputFields": [
                { "fieldName": "id", "type": "UNIQUE_ID" },
                { "fieldName": "email", "type": "EMAIL_ADDRESS", "matchKey": "email" },
                { "fieldName": "phone", "type": "PHONE_NUMBER", "matchKey": "phone" },
            ],
        })),
    )
    .await;
    assert_eq!(
        answer.status,
        200,
        "setup: the schema mapping {schema} must be created, got {} {}",
        answer.status,
        answer.raw()
    );
}

/// `POST /idnamespaces` — `CreateIdNamespace` over one Glue table, and the ARN it
/// minted.
async fn given_namespace(
    router: &MultiServiceRouter,
    namespace: &str,
    kind: &str,
    table: &str,
    schema: &str,
) -> String {
    let answer = entityresolution(
        router,
        "POST",
        "/idnamespaces",
        Some(json!({
            "idNamespaceName": namespace,
            "type": kind,
            "inputSourceConfig": [
                { "inputSourceARN": glue_table_arn(table), "schemaName": schema },
            ],
            "roleArn": role_arn(),
        })),
    )
    .await;
    assert_eq!(
        answer.status,
        200,
        "setup: the ID namespace {namespace} must be created, got {} {}",
        answer.status,
        answer.raw()
    );
    answer.text("idNamespaceArn")
}

/// `POST /idmappingworkflows` — `CreateIdMappingWorkflow`.
async fn given_workflow(router: &MultiServiceRouter, request: Value) -> Answer {
    let answer = entityresolution(router, "POST", "/idmappingworkflows", Some(request)).await;
    assert_eq!(
        answer.status,
        200,
        "setup: the ID mapping workflow must be created, got {} {}",
        answer.status,
        answer.raw()
    );
    answer
}

/// `POST /idmappingworkflows/{workflowName}/jobs` — `StartIdMappingJob`.
async fn start_job(router: &MultiServiceRouter, workflow: &str, body: Option<Value>) -> Answer {
    entityresolution(
        router,
        "POST",
        &format!("/idmappingworkflows/{workflow}/jobs"),
        body,
    )
    .await
}

/// `GET /idmappingworkflows/{workflowName}/jobs/{jobId}` — `GetIdMappingJob`.
async fn get_job(router: &MultiServiceRouter, workflow: &str, job_id: &str) -> Answer {
    entityresolution(
        router,
        "GET",
        &format!("/idmappingworkflows/{workflow}/jobs/{job_id}"),
        None,
    )
    .await
}

/// `GET /idmappingworkflows/{workflowName}/jobs` — `ListIdMappingJobs`, with the query
/// string a paging caller sends.
async fn list_jobs(router: &MultiServiceRouter, workflow: &str, query: &str) -> Answer {
    entityresolution(
        router,
        "GET",
        &format!("/idmappingworkflows/{workflow}/jobs{query}"),
        None,
    )
    .await
}

/// The `jobId` of every `JobSummary` a listing answered, in the order it answered them.
fn listed_job_ids(answer: &Answer) -> Vec<String> {
    answer
        .body
        .get("jobs")
        .and_then(Value::as_array)
        .map(|jobs| {
            jobs.iter()
                .map(|job| {
                    job.get("jobId")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Look at `GetIdMappingJob` again until the job reports a terminal `JobStatus`, and
/// answer that reply.
async fn settle(case: &str, router: &MultiServiceRouter, workflow: &str, job_id: &str) -> Answer {
    let deadline = Instant::now() + PHASE_DEADLINE;
    loop {
        let answer = get_job(router, workflow, job_id).await;
        assert_eq!(
            answer.status,
            200,
            "case {case:?}: expected HTTP 200 from GetIdMappingJob, got {} {}",
            answer.status,
            answer.raw()
        );
        let status = answer.text("status");
        if status == "SUCCEEDED" || status == "FAILED" {
            return answer;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the job never settled; last status {status:?} in {}",
            answer.raw()
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// The keys Amazon S3 holds under `prefix`, read out of the `<Key>` elements
/// `ListObjectsV2` answered with.
async fn keys_under(router: &MultiServiceRouter, prefix: &str) -> Vec<String> {
    let answer = s3(
        router,
        "GET",
        &format!("/{BUCKET}?list-type=2&prefix={prefix}"),
        Vec::new(),
    )
    .await;
    assert_eq!(
        answer.status,
        200,
        "the prefix {prefix:?} must be listable, got {} {}",
        answer.status,
        answer.raw()
    );
    answer
        .raw()
        .split("<Key>")
        .skip(1)
        .filter_map(|tail| tail.split_once("</Key>"))
        .map(|(key, _)| key.to_string())
        .collect()
}

/// The written ID mapping table: its header, then one row per mapping, read back through
/// `GetObject`.
async fn table_rows(router: &MultiServiceRouter, key: &str) -> Vec<Vec<String>> {
    let answer = s3(router, "GET", &format!("/{BUCKET}/{key}"), Vec::new()).await;
    assert_eq!(
        answer.status,
        200,
        "the written table {key:?} must be readable, got {} {}",
        answer.status,
        answer.raw()
    );
    answer
        .raw()
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| line.split(',').map(str::to_string).collect())
        .collect()
}

/// Whether `name` is the name one run's write gives the part it wrote: the fixed text
/// around the id of that write, which it carries as a hyphenated v4 UUID.
fn is_output_part_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(OUTPUT_PART_PREFIX) else {
        return false;
    };
    let Some(write_job_id) = rest.strip_suffix(OUTPUT_PART_SUFFIX) else {
        return false;
    };
    is_hyphenated_uuid_v4(write_job_id)
}

/// Whether `value` is a hyphenated v4 UUID: the 8-4-4-4-12 grouping of lower-case
/// hexadecimal, with the version digit opening the third group and the variant nibble the
/// fourth (RFC 4122).
fn is_hyphenated_uuid_v4(value: &str) -> bool {
    let groups: Vec<&str> = value.split('-').collect();
    if groups.len() != 5 {
        return false;
    }
    let shaped = groups.iter().zip([8usize, 4, 4, 4, 12]).all(|(group, width)| {
        group.len() == width
            && group
                .chars()
                .all(|digit| digit.is_ascii_hexdigit() && !digit.is_ascii_uppercase())
    });
    shaped
        && groups[2].starts_with('4')
        && groups[3].starts_with(['8', '9', 'a', 'b'])
}

/// The `(sourceNamespace, sourceId, targetNamespace, targetId, matchRule)` of every
/// mapping the object under `prefix` holds, with the header line checked.
async fn written_mappings(
    case: &str,
    router: &MultiServiceRouter,
    prefix: &str,
    job_id: &str,
) -> BTreeSet<(String, String, String, String, String)> {
    let keys: Vec<String> = keys_under(router, prefix)
        .await
        .into_iter()
        // One prefix holds the output of every run of its workflow, each under its own
        // job: this is about the table THIS job wrote.
        .filter(|key| key.contains(job_id))
        .collect();
    assert_eq!(
        keys.len(),
        1,
        "case {case:?}: the run must write exactly one object under {prefix:?}, got {keys:?}"
    );
    let key = &keys[0];
    // The run's output table lives under the RUN's own folder below the output path —
    // this job, then the outcome the table was written for — as the part file of the
    // write that produced it.
    let run_folder = format!("/{job_id}/success/");
    let part = key
        .split_once(run_folder.as_str())
        .map(|(_, part)| part)
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: the written object must sit under the run's own folder \
                 {run_folder:?}, got {key:?} for job {job_id:?}"
            )
        });
    assert!(
        !part.contains('/') && is_output_part_name(part),
        "case {case:?}: the written object must be named \
         part-00000-<write job id>-c000.csv, got {part:?} (whole key {key:?}) for job \
         {job_id:?}"
    );
    let rows = table_rows(router, key).await;
    assert_eq!(
        rows.first().map(Vec::as_slice),
        Some(
            [
                "SourceNamespace".to_string(),
                "SourceID".to_string(),
                "TargetNamespace".to_string(),
                "TargetID".to_string(),
                "MatchRule".to_string(),
            ]
            .as_slice()
        ),
        "case {case:?}: the written table must name its columns, got {rows:?}"
    );
    rows.into_iter()
        .skip(1)
        .map(|row| {
            assert_eq!(
                row.len(),
                5,
                "case {case:?}: every written row carries five columns, got {row:?}"
            );
            (
                row[0].clone(),
                row[1].clone(),
                row[2].clone(),
                row[3].clone(),
                row[4].clone(),
            )
        })
        .collect()
}

/// A rule over one matching key.
fn rule(name: &str, key: &str) -> Value {
    json!({ "ruleName": name, "matchingKeys": [key] })
}

/// `idMappingTechniques` for a rule-based workflow.
fn rule_based(rules: Value, record_matching_model: &str) -> Value {
    json!({
        "idMappingType": "RULE_BASED",
        "ruleBasedProperties": {
            "rules": rules,
            "ruleDefinitionType": "SOURCE",
            "attributeMatchingModel": "ONE_TO_ONE",
            "recordMatchingModel": record_matching_model,
        },
    })
}

/// One row: the tables a run reads, how the workflow maps them, and what the run must
/// therefore have written and counted.
struct Row {
    case: &'static str,
    /// Names this row's tables, schema, namespaces, workflow and key prefixes, so rows
    /// cannot collide.
    name: &'static str,
    source_csv: &'static str,
    target_csv: &'static str,
    rules: Value,
    /// `IdMappingRuleBasedProperties$recordMatchingModel`.
    record_matching_model: &'static str,
    /// Whether the workflow names its input sources as ID NAMESPACE ARNs rather than as
    /// Glue table ARNs, in which case the namespace's own `IdNamespaceType` is what says
    /// which side each is.
    through_namespaces: bool,
    /// Whether the workflow is created with an `incrementalRunConfig`.
    incremental_run_config: bool,
    /// The `jobType` the start names, when it names one.
    job_type: Option<&'static str>,
    /// Whether the start carries an `outputSourceConfig` of its own.
    job_output: bool,
    /// The `jobType` the job must run with.
    expected_job_type: &'static str,
    /// Every mapping the run must have written, as `(sourceId, targetId, ruleName)`.
    expected: &'static [(&'static str, &'static str, &'static str)],
    /// `metrics.inputRecords`: every row of the SOURCE input tables, readable or not —
    /// the records being mapped are the ones counted as processed.
    input_records: i64,
    /// `metrics.recordsNotProcessed`.
    not_processed: i64,
}

/// The rows: one per form the rule generalises over.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "one matching key, one source record reaching a target and one reaching none",
            name: "email",
            source_csv: "id,email,phone\n\
                         s1,ada@example.com,555-0100\n\
                         s2,zoe@example.com,555-0101\n",
            target_csv: "id,email,phone\n\
                         t1,ada@example.com,555-0900\n\
                         t2,bob@example.com,555-0901\n",
            rules: json!([rule("email", "email")]),
            record_matching_model: "MANY_SOURCE_TO_ONE_TARGET",
            through_namespaces: false,
            incremental_run_config: false,
            job_type: None,
            job_output: false,
            expected_job_type: "BATCH",
            expected: &[("s1", "t1", "email")],
            input_records: 2,
            not_processed: 0,
        },
        Row {
            case: "two rules, the second one reaching the target the first does not",
            name: "tworules",
            source_csv: "id,email,phone\n\
                         s1,ada@example.com,555-0100\n",
            target_csv: "id,email,phone\n\
                         t1,other@example.com,555-0100\n",
            rules: json!([rule("byemail", "email"), rule("byphone", "phone")]),
            record_matching_model: "MANY_SOURCE_TO_ONE_TARGET",
            through_namespaces: false,
            incremental_run_config: false,
            job_type: None,
            job_output: false,
            expected_job_type: "BATCH",
            expected: &[("s1", "t1", "byphone")],
            input_records: 1,
            not_processed: 0,
        },
        Row {
            case: "many source records resolving to one target record",
            name: "manytoone",
            source_csv: "id,email,phone\n\
                         s1,ada@example.com,555-0100\n\
                         s2,ada@example.com,555-0101\n",
            target_csv: "id,email,phone\n\
                         t1,ada@example.com,555-0900\n",
            rules: json!([rule("email", "email")]),
            record_matching_model: "MANY_SOURCE_TO_ONE_TARGET",
            through_namespaces: false,
            incremental_run_config: false,
            job_type: None,
            job_output: false,
            expected_job_type: "BATCH",
            expected: &[("s1", "t1", "email"), ("s2", "t1", "email")],
            input_records: 2,
            not_processed: 0,
        },
        Row {
            case: "one source record per target record, so the second source is left unmapped",
            name: "onetoone",
            source_csv: "id,email,phone\n\
                         s1,ada@example.com,555-0100\n\
                         s2,ada@example.com,555-0101\n",
            target_csv: "id,email,phone\n\
                         t1,ada@example.com,555-0900\n",
            rules: json!([rule("email", "email")]),
            record_matching_model: "ONE_SOURCE_TO_ONE_TARGET",
            through_namespaces: false,
            incremental_run_config: false,
            job_type: None,
            job_output: false,
            expected_job_type: "BATCH",
            expected: &[("s1", "t1", "email")],
            input_records: 2,
            not_processed: 0,
        },
        Row {
            case: "input sources named as the ID namespaces that hold the tables",
            name: "namespaced",
            source_csv: "id,email,phone\n\
                         s1,ada@example.com,555-0100\n",
            target_csv: "id,email,phone\n\
                         t1,ada@example.com,555-0900\n",
            rules: json!([rule("email", "email")]),
            record_matching_model: "MANY_SOURCE_TO_ONE_TARGET",
            through_namespaces: true,
            incremental_run_config: false,
            job_type: None,
            job_output: false,
            expected_job_type: "BATCH",
            expected: &[("s1", "t1", "email")],
            input_records: 1,
            not_processed: 0,
        },
        Row {
            case: "a row that cannot be read as a record of its table",
            name: "ragged",
            source_csv: "id,email,phone\n\
                         s1,ada@example.com,555-0100\n\
                         s2,ada@example.com\n",
            target_csv: "id,email,phone\n\
                         t1,ada@example.com,555-0900\n",
            rules: json!([rule("email", "email")]),
            record_matching_model: "MANY_SOURCE_TO_ONE_TARGET",
            through_namespaces: false,
            incremental_run_config: false,
            job_type: None,
            job_output: false,
            expected_job_type: "BATCH",
            expected: &[("s1", "t1", "email")],
            input_records: 2,
            not_processed: 1,
        },
        Row {
            case: "a workflow created with an incrementalRunConfig, so INCREMENTAL is the default",
            name: "incremental",
            source_csv: "id,email,phone\n\
                         s1,ada@example.com,555-0100\n",
            target_csv: "id,email,phone\n\
                         t1,ada@example.com,555-0900\n",
            rules: json!([rule("email", "email")]),
            record_matching_model: "MANY_SOURCE_TO_ONE_TARGET",
            through_namespaces: false,
            incremental_run_config: true,
            job_type: None,
            job_output: false,
            expected_job_type: "INCREMENTAL",
            expected: &[("s1", "t1", "email")],
            input_records: 1,
            not_processed: 0,
        },
        Row {
            case: "a start naming its own output source and its own jobType",
            name: "joboutput",
            source_csv: "id,email,phone\n\
                         s1,ada@example.com,555-0100\n",
            target_csv: "id,email,phone\n\
                         t1,ada@example.com,555-0900\n",
            rules: json!([rule("email", "email")]),
            record_matching_model: "MANY_SOURCE_TO_ONE_TARGET",
            through_namespaces: false,
            incremental_run_config: true,
            job_type: Some("BATCH"),
            job_output: true,
            expected_job_type: "BATCH",
            expected: &[("s1", "t1", "email")],
            input_records: 1,
            not_processed: 0,
        },
    ]
}

/// Where one row's run writes: the workflow's output path, and the job's own when the
/// start names one.
fn workflow_prefix(row: &Row) -> String {
    format!("out/{}/", row.name)
}

fn job_prefix(row: &Row) -> String {
    format!("joboutput/{}/", row.name)
}

/// Stage and catalogue one row's input tables, map its schema, create the namespaces it
/// names and create its workflow — and answer the `(sourceNamespace, targetNamespace)`
/// its mappings must carry.
async fn given_row(router: &MultiServiceRouter, row: &Row) -> (String, String) {
    let source_table = format!("{}_source", row.name);
    let target_table = format!("{}_target", row.name);
    let schema = format!("{}_schema", row.name);
    given_table(
        router,
        &source_table,
        &format!("in/{}/source/", row.name),
        row.source_csv,
    )
    .await;
    given_table(
        router,
        &target_table,
        &format!("in/{}/target/", row.name),
        row.target_csv,
    )
    .await;
    given_schema(router, &schema).await;

    let (sources, namespaces) = if row.through_namespaces {
        let source_arn = given_namespace(
            router,
            &format!("{}_src", row.name),
            "SOURCE",
            &source_table,
            &schema,
        )
        .await;
        let target_arn = given_namespace(
            router,
            &format!("{}_tgt", row.name),
            "TARGET",
            &target_table,
            &schema,
        )
        .await;
        (
            json!([
                { "inputSourceARN": source_arn },
                { "inputSourceARN": target_arn },
            ]),
            (source_arn, target_arn),
        )
    } else {
        (
            json!([
                {
                    "inputSourceARN": glue_table_arn(&source_table),
                    "schemaName": schema,
                    "type": "SOURCE",
                },
                {
                    "inputSourceARN": glue_table_arn(&target_table),
                    "schemaName": schema,
                    "type": "TARGET",
                },
            ]),
            (glue_table_arn(&source_table), glue_table_arn(&target_table)),
        )
    };

    let mut request = json!({
        "workflowName": format!("{}_flow", row.name),
        "inputSourceConfig": sources,
        "outputSourceConfig": [
            { "outputS3Path": format!("s3://{BUCKET}/{}", workflow_prefix(row)) },
        ],
        "idMappingTechniques": rule_based(row.rules.clone(), row.record_matching_model),
        "roleArn": role_arn(),
    });
    if row.incremental_run_config {
        request["incrementalRunConfig"] = json!({ "incrementalRunType": "ON_DEMAND" });
    }
    given_workflow(router, request).await;
    namespaces
}

/// The start request one row issues, when it carries a body at all.
fn start_request(row: &Row) -> Option<Value> {
    let mut body = json!({});
    if let Some(job_type) = row.job_type {
        body["jobType"] = json!(job_type);
    }
    if row.job_output {
        body["outputSourceConfig"] = json!([
            {
                "roleArn": role_arn(),
                "outputS3Path": format!("s3://{BUCKET}/{}", job_prefix(row)),
            },
        ]);
    }
    body.as_object()
        .is_some_and(|members| !members.is_empty())
        .then_some(body)
}

#[tokio::test]
async fn an_id_mapping_job_resolves_its_source_records_to_its_target_records() {
    let router = emulator();
    given_bucket(&router).await;
    given_database(&router).await;

    for row in rows() {
        let case = row.case;
        let workflow = format!("{}_flow", row.name);
        let (source_namespace, target_namespace) = given_row(&router, &row).await;

        let started = start_job(&router, &workflow, start_request(&row)).await;
        assert_eq!(
            started.status,
            200,
            "case {case:?}: expected HTTP 200 from StartIdMappingJob, got {} {}",
            started.status,
            started.raw()
        );
        let job_id = started.text("jobId");
        assert!(
            job_id.len() == 32 && job_id.chars().all(|digit| digit.is_ascii_hexdigit()),
            "case {case:?}: the minted jobId must be 32 hex characters, got {job_id:?}"
        );
        assert_eq!(
            started.text("jobType"),
            row.expected_job_type,
            "case {case:?}: expected the started job to run with {:?}, got {}",
            row.expected_job_type,
            started.raw()
        );
        let echoed = started.body.get("outputSourceConfig").cloned();
        assert_eq!(
            echoed.is_some(),
            row.job_output,
            "case {case:?}: only an output source the START carried is echoed, got {}",
            started.raw()
        );

        let settled = settle(case, &router, &workflow, &job_id).await;
        assert_eq!(
            settled.text("status"),
            "SUCCEEDED",
            "case {case:?}: a run that read its tables and wrote its table must succeed, \
             got {}",
            settled.raw()
        );
        assert_eq!(
            (
                settled.text("jobId"),
                settled.text("jobType"),
                settled.body.get("outputSourceConfig").cloned(),
            ),
            (job_id.clone(), row.expected_job_type.to_string(), echoed),
            "case {case:?}: the job reads back as the one the start minted, got {}",
            settled.raw()
        );
        assert_eq!(
            (
                settled.metric("inputRecords"),
                settled.metric("recordsNotProcessed"),
                settled.metric("totalRecordsProcessed"),
            ),
            (
                Some(row.input_records),
                Some(row.not_processed),
                Some(row.input_records - row.not_processed),
            ),
            "case {case:?}: the metrics count the rows the run read, got {}",
            settled.raw()
        );

        // The mappings the run resolved, as the written table holds them: one row per
        // mapping, naming the namespace each record came from.
        let expected: BTreeSet<(String, String, String, String, String)> = row
            .expected
            .iter()
            .map(|(source_id, target_id, rule_name)| {
                (
                    source_namespace.clone(),
                    (*source_id).to_string(),
                    target_namespace.clone(),
                    (*target_id).to_string(),
                    (*rule_name).to_string(),
                )
            })
            .collect();
        let prefix = if row.job_output {
            job_prefix(&row)
        } else {
            workflow_prefix(&row)
        };
        let written = written_mappings(case, &router, &prefix, &job_id).await;
        assert_eq!(
            written, expected,
            "case {case:?}: the written ID mapping table must hold exactly the mappings \
             the rules resolve"
        );

        // And the metrics agree with that table: the records taking part in it.
        let sources: BTreeSet<&String> = written.iter().map(|mapping| &mapping.1).collect();
        let targets: BTreeSet<&String> = written.iter().map(|mapping| &mapping.3).collect();
        assert_eq!(
            (
                settled.metric("totalMappedSourceRecords"),
                settled.metric("totalMappedTargetRecords"),
                settled.metric("totalMappedRecords"),
            ),
            (
                Some(sources.len() as i64),
                Some(targets.len() as i64),
                Some((sources.len() + targets.len()) as i64),
            ),
            "case {case:?}: the mapped counts must be the records of the written table, \
             got {}",
            settled.raw()
        );

        // A settled job is stable: reading it again answers the same body, so a read
        // never changes what a later caller sees.
        let again = get_job(&router, &workflow, &job_id).await;
        assert_eq!(
            again.body, settled.body,
            "case {case:?}: two reads of a settled job must be identical"
        );

        // And the workflow LISTS the run it holds, reporting the same job the reader
        // does.
        let listed = list_jobs(&router, &workflow, "").await;
        assert_eq!(
            listed.status,
            200,
            "case {case:?}: expected HTTP 200 from ListIdMappingJobs, got {} {}",
            listed.status,
            listed.raw()
        );
        assert_eq!(
            listed_job_ids(&listed),
            vec![job_id.clone()],
            "case {case:?}: the workflow lists the one run it holds, got {}",
            listed.raw()
        );
        let summary = listed.body["jobs"][0].clone();
        assert_eq!(
            (
                summary.get("status").and_then(Value::as_str),
                summary.get("startTime"),
                summary.get("endTime"),
            ),
            (
                Some(settled.text("status").as_str()),
                settled.body.get("startTime"),
                settled.body.get("endTime"),
            ),
            "case {case:?}: a listing and a read of one job cannot disagree, got {} and {}",
            listed.raw(),
            settled.raw()
        );
    }
}

#[tokio::test]
async fn an_incremental_run_adds_to_the_table_a_batch_run_replaces() {
    let router = emulator();
    given_bucket(&router).await;
    given_database(&router).await;

    let row = Row {
        case: "runs of one workflow",
        name: "runs",
        source_csv: "id,email,phone\ns1,ada@example.com,555-0100\n",
        target_csv: "id,email,phone\n\
                     t1,ada@example.com,555-0900\n\
                     t2,bob@example.com,555-0901\n",
        rules: json!([rule("email", "email")]),
        record_matching_model: "MANY_SOURCE_TO_ONE_TARGET",
        through_namespaces: false,
        incremental_run_config: true,
        job_type: None,
        job_output: false,
        expected_job_type: "INCREMENTAL",
        expected: &[("s1", "t1", "email")],
        input_records: 3,
        not_processed: 0,
    };
    let workflow = format!("{}_flow", row.name);
    given_row(&router, &row).await;

    // The FIRST incremental run: one mapping, and it is new.
    let first = start_job(&router, &workflow, None).await;
    let first_id = first.text("jobId");
    assert_eq!(
        first.text("jobType"),
        "INCREMENTAL",
        "case first run: the workflow's incrementalRunConfig makes INCREMENTAL the \
         default, got {}",
        first.raw()
    );
    let settled = settle("first run", &router, &workflow, &first_id).await;
    assert_eq!(
        (
            settled.metric("totalMappedSourceRecords"),
            settled.metric("newMappedSourceRecords"),
            settled.metric("mappedSourceRecordsRemoved"),
        ),
        (Some(1), Some(1), Some(0)),
        "case first run: every mapping of the first run is new, got {}",
        settled.raw()
    );
    assert_eq!(
        written_mappings("first run", &router, &workflow_prefix(&row), &first_id)
            .await
            .len(),
        1,
        "case first run: the run writes the one mapping it resolved"
    );

    // A second source record arrives, so the next incremental run has new data to map.
    let staged = s3(
        &router,
        "PUT",
        &format!("/{BUCKET}/in/{}/source/part-00001.csv", row.name),
        b"id,email,phone\ns2,bob@example.com,555-0101\n".to_vec(),
    )
    .await;
    assert_eq!(
        staged.status,
        200,
        "setup: the second source object must be stored, got {} {}",
        staged.status,
        staged.raw()
    );

    let second = start_job(&router, &workflow, None).await;
    let second_id = second.text("jobId");
    assert_ne!(
        second_id, first_id,
        "case second run: a new start mints a new jobId"
    );
    let settled = settle("second run", &router, &workflow, &second_id).await;
    assert_eq!(
        (
            settled.metric("totalMappedSourceRecords"),
            settled.metric("newMappedSourceRecords"),
            settled.metric("mappedSourceRecordsRemoved"),
        ),
        (Some(2), Some(1), Some(0)),
        "case second run: an incremental run keeps what the first mapped and counts only \
         what it added, got {}",
        settled.raw()
    );
    assert_eq!(
        written_mappings("second run", &router, &workflow_prefix(&row), &second_id)
            .await
            .len(),
        1,
        "case second run: an incremental run writes only the mapping that is new"
    );

    // A BATCH run of the same workflow processes everything regardless of previous runs,
    // so it writes the whole table and adds nothing.
    let third = start_job(&router, &workflow, Some(json!({ "jobType": "BATCH" }))).await;
    let third_id = third.text("jobId");
    assert_eq!(
        third.text("jobType"),
        "BATCH",
        "case batch run: the start's own jobType is the one the job runs with, got {}",
        third.raw()
    );
    let settled = settle("batch run", &router, &workflow, &third_id).await;
    assert_eq!(
        (
            settled.metric("totalMappedSourceRecords"),
            settled.metric("newMappedSourceRecords"),
            settled.metric("mappedSourceRecordsRemoved"),
        ),
        (Some(2), Some(0), Some(0)),
        "case batch run: a batch run of the same input holds the same table, got {}",
        settled.raw()
    );
    assert_eq!(
        written_mappings("batch run", &router, &workflow_prefix(&row), &third_id)
            .await
            .len(),
        2,
        "case batch run: a batch run writes the whole table it resolved"
    );

    // Every run of the workflow is listed, and a page bound is honoured: the token the
    // listing answers continues at the first job it did not return.
    let mut paged: Vec<String> = Vec::new();
    let mut query = "?maxResults=1".to_string();
    loop {
        let listed = list_jobs(&router, &workflow, &query).await;
        assert_eq!(
            listed.status,
            200,
            "case paging: expected HTTP 200 from ListIdMappingJobs, got {} {}",
            listed.status,
            listed.raw()
        );
        let page = listed_job_ids(&listed);
        assert_eq!(
            page.len(),
            1,
            "case paging: a page of one holds one job, got {}",
            listed.raw()
        );
        paged.extend(page);
        let Some(token) = listed.body.get("nextToken").and_then(Value::as_str) else {
            break;
        };
        query = format!("?maxResults=1&nextToken={token}");
    }
    assert_eq!(
        paged.iter().collect::<BTreeSet<_>>(),
        [&first_id, &second_id, &third_id]
            .into_iter()
            .collect::<BTreeSet<_>>(),
        "case paging: paging over the workflow's jobs reaches every run it holds, got \
         {paged:?}"
    );
}

#[tokio::test]
async fn a_delete_only_run_processes_no_record_and_writes_no_object() {
    let router = emulator();
    given_bucket(&router).await;
    given_database(&router).await;

    let row = Row {
        case: "delete only",
        name: "deleteonly",
        source_csv: "id,email,phone\ns1,ada@example.com,555-0100\n",
        target_csv: "id,email,phone\nt1,ada@example.com,555-0900\n",
        rules: json!([rule("email", "email")]),
        record_matching_model: "MANY_SOURCE_TO_ONE_TARGET",
        through_namespaces: false,
        incremental_run_config: false,
        job_type: Some("DELETE_ONLY"),
        job_output: false,
        expected_job_type: "DELETE_ONLY",
        expected: &[],
        input_records: 0,
        not_processed: 0,
    };
    let workflow = format!("{}_flow", row.name);
    given_row(&router, &row).await;

    let started = start_job(&router, &workflow, start_request(&row)).await;
    assert_eq!(
        started.status,
        200,
        "case delete only: expected HTTP 200 from StartIdMappingJob, got {} {}",
        started.status,
        started.raw()
    );
    let job_id = started.text("jobId");
    let settled = settle("delete only", &router, &workflow, &job_id).await;
    assert_eq!(
        (
            settled.text("status"),
            settled.text("jobType"),
            settled.metric("inputRecords"),
            settled.metric("deleteRecordsProcessed"),
            settled.metric("totalMappedSourceRecords"),
        ),
        (
            "SUCCEEDED".to_string(),
            "DELETE_ONLY".to_string(),
            Some(0),
            Some(0),
            Some(0),
        ),
        "case delete only: a run with no deletion request to process counts none, got {}",
        settled.raw()
    );
    assert!(
        keys_under(&router, &workflow_prefix(&row)).await.is_empty(),
        "case delete only: a run that mapped nothing writes no object"
    );
}

#[tokio::test]
async fn a_workflow_this_emulator_does_not_map_fails_its_job_with_the_reason() {
    let router = emulator();
    given_bucket(&router).await;
    given_database(&router).await;

    let name = "provider";
    let workflow = format!("{name}_flow");
    given_table(
        &router,
        &format!("{name}_source"),
        &format!("in/{name}/source/"),
        "id,email,phone\ns1,ada@example.com,555-0100\n",
    )
    .await;
    given_schema(&router, &format!("{name}_schema")).await;
    given_workflow(
        &router,
        json!({
            "workflowName": workflow,
            "inputSourceConfig": [
                {
                    "inputSourceARN": glue_table_arn(&format!("{name}_source")),
                    "schemaName": format!("{name}_schema"),
                    "type": "SOURCE",
                },
            ],
            "outputSourceConfig": [
                { "outputS3Path": format!("s3://{BUCKET}/out/{name}/") },
            ],
            // A provider-based workflow maps through a third-party provider service,
            // which nothing in this emulator runs.
            "idMappingTechniques": {
                "idMappingType": "PROVIDER",
                "providerProperties": {
                    "providerServiceArn": format!(
                        "arn:aws:entityresolution:{REGION}::providerservice/LiveRamp/IdentityResolution"
                    ),
                },
            },
            "roleArn": role_arn(),
        }),
    )
    .await;

    let started = start_job(&router, &workflow, None).await;
    assert_eq!(
        started.status,
        200,
        "case provider: a job is admitted first and runs afterwards, got {} {}",
        started.status,
        started.raw()
    );
    let job_id = started.text("jobId");
    let settled = settle("provider", &router, &workflow, &job_id).await;
    assert_eq!(
        settled.text("status"),
        "FAILED",
        "case provider: there is no success for work nothing performed, got {}",
        settled.raw()
    );
    let reason = settled
        .body
        .get("errorDetails")
        .and_then(|details| details.get("errorMessage"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    assert!(
        reason.contains("PROVIDER"),
        "case provider: the failure names the mapping this emulator does not run, got \
         {reason:?}"
    );
    assert!(
        settled.body.get("metrics").is_none(),
        "case provider: a run that counted nothing reports no metrics, got {}",
        settled.raw()
    );
    assert!(
        keys_under(&router, &format!("out/{name}/")).await.is_empty(),
        "case provider: a failed run writes no object"
    );
}

#[tokio::test]
async fn an_unknown_workflow_or_job_is_refused_with_resource_not_found() {
    let router = emulator();
    given_bucket(&router).await;
    given_database(&router).await;

    // A workflow that was never created: the start is refused before anything is minted.
    let refused = start_job(&router, "never_created", None).await;
    assert_eq!(
        (refused.status, refused.error_code.as_deref()),
        (404, Some("ResourceNotFoundException")),
        "case a never-created workflow: expected 404 ResourceNotFoundException, got {} {}",
        refused.status,
        refused.raw()
    );
    assert_eq!(
        refused.text("message"),
        "Workflow not found.",
        "case a never-created workflow: the start names the resource it could not find, \
         got {}",
        refused.raw()
    );
    assert!(
        refused.body.get("jobId").is_none(),
        "case a never-created workflow: a refused start mints no job, got {}",
        refused.raw()
    );

    let row = Row {
        case: "reads",
        name: "reads",
        source_csv: "id,email,phone\ns1,ada@example.com,555-0100\n",
        target_csv: "id,email,phone\nt1,ada@example.com,555-0900\n",
        rules: json!([rule("email", "email")]),
        record_matching_model: "MANY_SOURCE_TO_ONE_TARGET",
        through_namespaces: false,
        incremental_run_config: false,
        job_type: None,
        job_output: false,
        expected_job_type: "BATCH",
        expected: &[("s1", "t1", "email")],
        input_records: 2,
        not_processed: 0,
    };
    let workflow = format!("{}_flow", row.name);
    given_row(&router, &row).await;
    let started = start_job(&router, &workflow, None).await;
    let job_id = started.text("jobId");

    // A job id of the right form that no workflow holds is the missing JOB; a workflow
    // that does not exist is the missing WORKFLOW, whichever job id is asked for.
    let unknown_job = get_job(&router, &workflow, &"0".repeat(32)).await;
    assert_eq!(
        (
            unknown_job.status,
            unknown_job.error_code.as_deref(),
            unknown_job.text("message"),
        ),
        (
            404,
            Some("ResourceNotFoundException"),
            "IdMappingJob Not Found".to_string(),
        ),
        "case an unknown job id: expected the missing job, got {} {}",
        unknown_job.status,
        unknown_job.raw()
    );
    let unknown_workflow = get_job(&router, "never_created", &job_id).await;
    assert_eq!(
        (
            unknown_workflow.status,
            unknown_workflow.error_code.as_deref(),
            unknown_workflow.text("message"),
        ),
        (
            404,
            Some("ResourceNotFoundException"),
            "IdMappingWorkflow Not Found".to_string(),
        ),
        "case an unknown workflow: expected the missing workflow, got {} {}",
        unknown_workflow.status,
        unknown_workflow.raw()
    );
    // The jobs are listed ON a workflow, so a workflow that does not exist is reported
    // as missing rather than as an empty page — in the jobs collection's OWN text, which
    // is not the job reader's.
    let unlistable = list_jobs(&router, "never_created", "").await;
    assert_eq!(
        (
            unlistable.status,
            unlistable.error_code.as_deref(),
            unlistable.text("message"),
        ),
        (
            404,
            Some("ResourceNotFoundException"),
            "Workflow not found.".to_string(),
        ),
        "case listing an unknown workflow: expected the missing workflow, got {} {}",
        unlistable.status,
        unlistable.raw()
    );

    // The label admits the workflow's ARN as well as its name, and both address the same
    // job.
    let arn = format!(
        "arn:aws:entityresolution:{REGION}:{}:idmappingworkflow/{workflow}",
        engine::emulator_account_id()
    );
    let encoded = arn.replace('/', "%2F");
    let by_arn = get_job(&router, &encoded, &job_id).await;
    assert_eq!(
        (by_arn.status, by_arn.text("jobId")),
        (200, job_id.clone()),
        "case the workflow's ARN: either form of the label addresses the same job, got {} {}",
        by_arn.status,
        by_arn.raw()
    );

    settle("reads", &router, &workflow, &job_id).await;

    // Deleting the workflow takes its runs with it: the job is no longer readable, and
    // the workflow is what is reported missing.
    let deleted = entityresolution(
        &router,
        "DELETE",
        &format!("/idmappingworkflows/{workflow}"),
        None,
    )
    .await;
    assert_eq!(
        deleted.status,
        200,
        "case a deleted workflow: the delete must succeed, got {} {}",
        deleted.status,
        deleted.raw()
    );
    let orphan = get_job(&router, &workflow, &job_id).await;
    assert_eq!(
        (orphan.status, orphan.text("message")),
        (404, "IdMappingWorkflow Not Found".to_string()),
        "case a deleted workflow: its runs go with it, got {} {}",
        orphan.status,
        orphan.raw()
    );
    let orphan_listing = list_jobs(&router, &workflow, "").await;
    assert_eq!(
        (orphan_listing.status, orphan_listing.text("message")),
        (404, "Workflow not found.".to_string()),
        "case a deleted workflow: nothing of it is listed, got {} {}",
        orphan_listing.status,
        orphan_listing.raw()
    );
}

#[tokio::test]
async fn a_workflow_with_a_job_in_progress_refuses_a_second_start() {
    let router = emulator();
    given_bucket(&router).await;
    given_database(&router).await;

    let row = Row {
        case: "one run at a time",
        name: "oneatatime",
        source_csv: "id,email,phone\ns1,ada@example.com,555-0100\n",
        target_csv: "id,email,phone\nt1,ada@example.com,555-0900\n",
        rules: json!([rule("email", "email")]),
        record_matching_model: "MANY_SOURCE_TO_ONE_TARGET",
        through_namespaces: false,
        incremental_run_config: false,
        job_type: None,
        job_output: false,
        expected_job_type: "BATCH",
        expected: &[("s1", "t1", "email")],
        input_records: 2,
        not_processed: 0,
    };
    let workflow = format!("{}_flow", row.name);
    given_row(&router, &row).await;

    let first = start_job(&router, &workflow, None).await;
    let first_id = first.text("jobId");
    assert_eq!(
        first.status,
        200,
        "case one run at a time: the first start must succeed, got {} {}",
        first.status,
        first.raw()
    );

    let refused = start_job(&router, &workflow, None).await;
    assert_eq!(
        (refused.status, refused.error_code.as_deref()),
        (400, Some("ConflictException")),
        "case one run at a time: a second start while a job is in progress must be \
         refused, got {} {}",
        refused.status,
        refused.raw()
    );
    assert!(
        refused.body.get("jobId").is_none(),
        "case one run at a time: a refused start mints no job, got {}",
        refused.raw()
    );

    // Once the first job is terminal the slot is free again, and the new job is a
    // DIFFERENT one that starts its own lifecycle.
    settle("one run at a time", &router, &workflow, &first_id).await;
    let second = start_job(&router, &workflow, None).await;
    assert_eq!(
        second.status,
        200,
        "case one run at a time: a start after the previous job settled must succeed, got \
         {} {}",
        second.status,
        second.raw()
    );
    assert_ne!(
        second.text("jobId"),
        first_id,
        "case one run at a time: a new start mints a new jobId"
    );
}
