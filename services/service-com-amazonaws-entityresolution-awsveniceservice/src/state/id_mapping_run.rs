// SPDX-License-Identifier: CC0-1.0

//! What an ID mapping job's RUN does: read the records of the workflow's `SOURCE` and
//! `TARGET` input sources, resolve each source record to the target record the
//! workflow's rules map it to, and write the mappings as the ID mapping table.
//!
//! `StartIdMappingJob` "starts the IdMappingJob of a workflow" (model:
//! `StartIdMappingJob`), and the point of that job is the ID mapping table: "the
//! `SOURCE` contains configurations for `sourceId` data that will be processed in an ID
//! mapping workflow" and "the `TARGET` contains a configuration of `targetId` which all
//! `sourceIds` will resolve to"
//! (`smithy_query(query="shape",shape="IdMappingWorkflowInputSource")`), so a run
//! resolves source records to target records and records which `sourceId` resolved to
//! which `targetId`. A job is admitted FIRST and runs afterwards — the start answers a
//! `jobId` and the job reaches a terminal status on its own — so a workflow whose input
//! cannot be read is never a refusal at the door: the job is admitted, runs, and ends
//! `FAILED` carrying the diagnosis as its modelled `ErrorDetails$errorMessage`. The
//! clock decides WHEN the terminal status is reported
//! ([`super::IdMappingJob::materialize_due`]); this module decides WHICH status it is,
//! by doing the work and answering the outcome it reached. There is no success to report
//! for work that read nothing and mapped nothing.
//!
//! What a run READS is resolved and read exactly as a matching job's input is, through
//! [`super::matching_run`]: an input source's Glue table comes out of the AWS Glue Data
//! Catalog on the shared engine, and its objects are read from Amazon S3 over the
//! emulator's own in-process callback, under every bound that module states. The one
//! difference is WHICH records: an ID mapping workflow's `inputSourceARN` is an ID
//! namespace ARN, a matching workflow ARN or a Glue table ARN, and the first two are not
//! tables — an ID namespace is itself configured with the Glue tables its records live in
//! (`IdNamespace$inputSourceConfig`), and the records of a matching workflow are the ones
//! THAT workflow has processed, which this service holds in that workflow's own index.
//!
//! What a run WRITES depends on its `jobType`, which is the one place the model defines
//! a run against the workflow's earlier runs
//! (`smithy_query(query="operation",operation="StartIdMappingJob")`):
//!
//! * `BATCH` processes "all data \[…\] from the input source, regardless of previous job
//!   runs", so the run REPLACES the workflow's ID mapping table and writes the whole
//!   table it resolved;
//! * `INCREMENTAL` processes "only new or changed data \[…\] since the last job run", so
//!   the run merges what it resolved into the stored table and writes only the mappings
//!   that are new or changed;
//! * `DELETE_ONLY` processes "only deletion requests from BatchDeleteUniqueIds". This
//!   service records a deletion request against a rule-based MATCHING workflow —
//!   `BatchDeleteUniqueId` "deletes multiple unique IDs in a matching workflow"
//!   (`smithy_query(query="doc",shape="BatchDeleteUniqueId")`) and its `workflowName`
//!   names one — so an ID mapping workflow holds no such request: such a run processes
//!   no record, removes no mapping and writes no object, and reports exactly that.

use std::collections::{BTreeSet, HashMap};

use super::match_groups::{ResolvedRule, RunRecord};
use super::matching_run;
use super::{
    job_type, ComAmazonawsEntityresolutionAwsveniceserviceState as State, IdMapping,
    IdMappingTable, IdMappingWorkflow, JobOutcome, MAX_ID_MAPPINGS_PER_WORKFLOW,
};
use crate::ops::types::{IdMappingJobMetrics, IdMappingJobOutputSource};

/// The `IdMappingType` whose mapping this emulator runs: the rules the workflow
/// declares. One of the two values the enum publishes
/// (`ID_MAPPING_TYPE_VALUES` = `PROVIDER | RULE_BASED`); the other maps through a
/// third-party provider service, which nothing here runs.
const RULE_BASED: &str = "RULE_BASED";

/// The two `IdNamespaceType` values (`ID_NAMESPACE_TYPE_VALUES` = `SOURCE | TARGET`),
/// which is what says whether an input source's records are the ones being mapped or
/// the ones they resolve to.
const SOURCE: &str = "SOURCE";
const TARGET: &str = "TARGET";

/// The `RecordMatchingModel` under which "only one record in the source can be matched
/// to the same record in the target"
/// (`smithy_query(query="shape",shape="IdMappingRuleBasedProperties")`). Under the other
/// value (`MANY_SOURCE_TO_ONE_TARGET`) many source records may resolve to one target
/// record.
const ONE_SOURCE_TO_ONE_TARGET: &str = "ONE_SOURCE_TO_ONE_TARGET";

/// The ID mapping table's columns: which namespace and id was mapped, which namespace
/// and id it resolves to, and the rule that mapped them.
///
/// CHOSEN for this emulator — the model fixes no layout for the written table — and
/// written comma-separated by the `csv` crate, which is the form this service reads its
/// own input tables in, so one run's output table is readable as another workflow's
/// input.
const SOURCE_NAMESPACE_COLUMN: &str = "SourceNamespace";
const SOURCE_ID_COLUMN: &str = "SourceID";
const TARGET_NAMESPACE_COLUMN: &str = "TargetNamespace";
const TARGET_ID_COLUMN: &str = "TargetID";
const MATCH_RULE_COLUMN: &str = "MatchRule";

/// What a run needs in order to be performed, copied out of the store under its lock so
/// nothing is read from the store while Glue or Amazon S3 is being called.
#[derive(Debug, Clone)]
pub enum RunPlan {
    /// Everything the run reads, maps and writes.
    Ready(Box<ReadyRun>),
    /// A `DELETE_ONLY` run: its input is the deletion requests the workflow holds, and
    /// an ID mapping workflow holds none (see this module's docs), so the run processes
    /// nothing and the table it would change is the one it leaves alone.
    DeleteOnly(Box<IdMappingTable>),
    /// The run cannot be performed and the reason is already settled, without reading
    /// anything: the workflow maps in a way this emulator does not run, names an input
    /// this emulator does not read, or has nowhere to write.
    Unperformable(String),
}

/// A run that can be attempted: which records it reads as source and as target, which
/// rules it maps on, where the mappings go and what earlier runs already mapped.
#[derive(Debug, Clone)]
pub struct ReadyRun {
    /// The workflow being run, which is part of the output table's prefix.
    pub workflow_name: String,
    /// The `jobId` of the run, which is the rest of that prefix: two runs of one
    /// workflow therefore write two output tables rather than overwriting each other.
    pub job_id: String,
    /// The `jobType` the job runs with, which decides what the run writes and what it
    /// leaves in the stored table.
    pub job_type: String,
    /// The `SOURCE` input sources, in the order the workflow declares them.
    pub sources: Vec<RecordSource>,
    /// The `TARGET` input sources, in the same order.
    pub targets: Vec<RecordSource>,
    /// The workflow's rules with each `matchingKey` already resolved to the schema
    /// fields it compares.
    pub rules: Vec<ResolvedRule>,
    /// Whether one target record may take at most one source record.
    pub one_source_to_one_target: bool,
    /// Where the mappings go: the `outputS3Path` of the job's own output source, else
    /// of the workflow's.
    pub output_s3_path: String,
    /// The mappings this workflow's earlier runs produced.
    pub existing: IdMappingTable,
}

/// Where ONE side's records come from.
///
/// `InputSourceARN` admits a Glue table, an ID namespace and a MATCHING WORKFLOW
/// (`smithy_query(query="shape",shape="IdMappingWorkflowInputSource"`), and the last of
/// those is not a table at all: the records of a matching workflow are the ones that
/// workflow has PROCESSED, which this service holds itself.
#[derive(Debug, Clone)]
pub enum RecordSource {
    /// A Glue table, read from its Amazon S3 location.
    Table(matching_run::SourceRead),
    /// The records a matching workflow has processed, taken from that workflow's own
    /// match index under the store's lock — nothing is read outside this service for
    /// them.
    Processed(Vec<RunRecord>),
}

impl RecordSource {
    /// The Glue table this source reads, when it is one.
    fn table(&self) -> Option<&matching_run::SourceRead> {
        match self {
            Self::Table(table) => Some(table),
            Self::Processed(_) => None,
        }
    }

    /// The records already in hand, when this source carries them.
    fn processed(&self) -> Option<&[RunRecord]> {
        match self {
            Self::Table(_) => None,
            Self::Processed(records) => Some(records),
        }
    }
}

/// What `workflow` would run with, read out of `store`.
///
/// Decided entirely from the workflow, the ID namespaces its input sources name and the
/// schema mappings behind them, so nothing outside this service is touched while its
/// store is locked.
pub fn plan(
    store: &State,
    workflow: &IdMappingWorkflow,
    job_id: &str,
    job_type: &str,
    job_output: Option<&[IdMappingJobOutputSource]>,
) -> RunPlan {
    let existing = store.id_mapping_table(&workflow.workflow_name);
    if job_type == job_type::DELETE_ONLY {
        return RunPlan::DeleteOnly(Box::new(existing));
    }
    if workflow.id_mapping_techniques.id_mapping_type != RULE_BASED {
        return RunPlan::Unperformable(format!(
            "The workflow maps ids with {}, which this emulator does not run; it runs \
             {RULE_BASED} workflows.",
            workflow.id_mapping_techniques.id_mapping_type
        ));
    }

    // Where the mappings go: the JOB's own output source when the start carried one —
    // `StartIdMappingJob` takes an `outputSourceConfig` of its own — else the
    // workflow's. `IdMappingJobOutputSourceConfig` and
    // `IdMappingWorkflowOutputSourceConfig` are both `length 1..1`, so the first entry
    // is the one a run writes to.
    let Some(output_s3_path) = job_output
        .and_then(<[IdMappingJobOutputSource]>::first)
        .map(|output| output.output_s3_path.clone())
        .or_else(|| {
            workflow
                .output_source_config
                .as_ref()
                .and_then(|config| config.first())
                .map(|output| output.output_s3_path.clone())
        })
        .filter(|path| !path.is_empty())
    else {
        return RunPlan::Unperformable(
            "Neither the job nor the workflow names an output S3 path, so the run has \
             nowhere to write its ID mapping table."
                .to_string(),
        );
    };
    if matching_run::s3_location(&output_s3_path).is_none() {
        return RunPlan::Unperformable(format!(
            "The output path {output_s3_path} does not name an S3 location."
        ));
    }

    let mut sources: Vec<RecordSource> = Vec::new();
    let mut targets: Vec<RecordSource> = Vec::new();
    // Every schema the workflow's records are described by, which is what a
    // `matchingKey` resolves against — the schemas of the namespaces and matching
    // workflows its input sources name included, because those records are described by
    // the schemas THOSE resources were configured with.
    let mut schema_names: Vec<String> = Vec::new();
    for source in &workflow.input_source_config {
        let resolved = match input_source_records(store, source) {
            Ok(resolved) => resolved,
            Err(reason) => return RunPlan::Unperformable(reason),
        };
        let Some(role) = resolved.role else {
            return RunPlan::Unperformable(format!(
                "The input source {} names neither {SOURCE} nor {TARGET}, so the run \
                 cannot tell which of its records resolve to which.",
                source.input_source_arn
            ));
        };
        for schema_name in resolved.schema_names {
            if !schema_names.contains(&schema_name) {
                schema_names.push(schema_name);
            }
        }
        for records in resolved.records {
            if role == SOURCE {
                sources.push(records);
            } else {
                targets.push(records);
            }
        }
    }

    // Each rule's matching keys are resolved to schema fields ONCE here, under the
    // store's lock, by the same resolution every other rule-based path of this service
    // uses ([`State::matching_key_fields_of`]).
    let borrowed: Vec<&str> = schema_names.iter().map(String::as_str).collect();
    let rules: Vec<ResolvedRule> = workflow_rules(workflow)
        .iter()
        .map(|rule| ResolvedRule {
            rule_name: rule.rule_name.clone(),
            fields: rule
                .matching_keys
                .iter()
                .map(|key| store.matching_key_fields_of(&borrowed, key))
                .collect(),
        })
        .collect();

    RunPlan::Ready(Box::new(ReadyRun {
        workflow_name: workflow.workflow_name.clone(),
        job_id: job_id.to_string(),
        job_type: job_type.to_string(),
        sources,
        targets,
        rules,
        one_source_to_one_target: workflow
            .id_mapping_techniques
            .rule_based_properties
            .as_ref()
            .is_some_and(|properties| properties.record_matching_model == ONE_SOURCE_TO_ONE_TARGET),
        output_s3_path,
        existing,
    }))
}

/// The rules an ID mapping workflow maps on.
///
/// `IdMappingTechniques$ruleBasedProperties` carries them
/// (`smithy_query(query="shape",shape="IdMappingRuleBasedProperties")`); a workflow
/// whose techniques carry none has no rule, so nothing can be mapped and the run
/// resolves no mapping at all.
fn workflow_rules(workflow: &IdMappingWorkflow) -> &[crate::ops::types::Rule] {
    workflow
        .id_mapping_techniques
        .rule_based_properties
        .as_ref()
        .and_then(|properties| properties.rules.as_deref())
        .unwrap_or_default()
}

/// What ONE of a workflow's input sources contributes: whether its records are a
/// `SOURCE` or a `TARGET`, where those records come from, and the schemas they are
/// described by.
struct InputSourceRecords {
    role: Option<String>,
    schema_names: Vec<String>,
    records: Vec<RecordSource>,
}

/// Resolve one `IdMappingWorkflowInputSource` to where its records come from, or answer
/// the reason the run could not be performed.
///
/// `InputSourceARN` admits an ID namespace, a matching workflow and a Glue table
/// (`smithy_query(query="shape",shape="IdMappingWorkflowInputSource")`), and each is
/// read where its records actually live:
///
/// * a Glue table ARN is read directly, described by the input source's own
///   `schemaName`;
/// * an ID namespace ARN is read through the tables the NAMESPACE is configured with
///   (`IdNamespace$inputSourceConfig`, each entry naming a Glue table and the schema it
///   is described by), and the namespace's own `IdNamespaceType` says which side it is
///   when the input source does not;
/// * a matching workflow ARN names the records THAT workflow has PROCESSED — `GetMatchId`
///   "returns the corresponding Match ID of a customer record if the record has been
///   processed in a rule-based matching workflow"
///   (`smithy_query(query="doc",shape="GetMatchId")`) — so they are taken from that
///   workflow's own index in this store, described by the schemas the matching workflow's
///   input sources name. A workflow that has processed nothing contributes no record.
fn input_source_records(
    store: &State,
    source: &crate::ops::types::IdMappingWorkflowInputSource,
) -> Result<InputSourceRecords, String> {
    let role = source.r#type.clone();
    if matching_run::glue_table_arn_parts(&source.input_source_arn).is_some() {
        let table = glue_source(
            &source.input_source_arn,
            &source.input_source_arn,
            store,
            source.schema_name.as_deref(),
        )?;
        return Ok(InputSourceRecords {
            role,
            schema_names: source.schema_name.clone().into_iter().collect(),
            records: vec![RecordSource::Table(table)],
        });
    }
    let Some((resource_type, name)) = source
        .input_source_arn
        .rsplit_once(':')
        .and_then(|(_, resource)| resource.split_once('/'))
    else {
        return Err(format!(
            "The input source {} does not name a resource an ID mapping job reads.",
            source.input_source_arn
        ));
    };
    if resource_type == super::MATCHING_WORKFLOW_RESOURCE_TYPE {
        let Some(matching) = store.matching_workflows.get(name) else {
            return Err(format!(
                "The input source {} is not held by this account, so the run has no \
                 records to read for it.",
                source.input_source_arn
            ));
        };
        // The records of a matching workflow are the ones it has PROCESSED, which this
        // service holds in that workflow's own index. Each is reported under the
        // `inputSourceARN` the ID MAPPING workflow names, because that is the namespace
        // the mapping records it came from.
        let records: Vec<RunRecord> = store
            .match_index
            .get(name)
            .into_iter()
            .flat_map(::std::collections::BTreeMap::values)
            .map(|indexed| RunRecord {
                input_source_arn: source.input_source_arn.clone(),
                unique_id: Some(indexed.unique_id.clone()),
                normalize: false,
                attributes: indexed.record_attribute_map.clone(),
            })
            .collect();
        // Those records are described by the schemas the MATCHING workflow's input
        // sources name, which is what its own rules resolve against; an input source
        // that names a schema of its own is honoured as well.
        let mut schema_names: Vec<String> = source.schema_name.clone().into_iter().collect();
        for input in &matching.input_source_config {
            if !schema_names.contains(&input.schema_name) {
                schema_names.push(input.schema_name.clone());
            }
        }
        return Ok(InputSourceRecords {
            role,
            schema_names,
            records: vec![RecordSource::Processed(records)],
        });
    }
    if resource_type != super::ID_NAMESPACE_RESOURCE_TYPE {
        return Err(format!(
            "The input source {} names a {resource_type}, which this emulator does not \
             read as an ID mapping input.",
            source.input_source_arn
        ));
    }
    let Some(namespace) = store.id_namespaces.get(name) else {
        return Err(format!(
            "The input source {} is not held by this account, so the run has no records \
             to read for it.",
            source.input_source_arn
        ));
    };
    let mut schema_names: Vec<String> = source.schema_name.clone().into_iter().collect();
    let mut records = Vec::new();
    for entry in namespace.input_source_config.iter().flatten() {
        let table = glue_source(
            &entry.input_source_arn,
            &source.input_source_arn,
            store,
            entry.schema_name.as_deref(),
        )?;
        if let Some(schema_name) = entry.schema_name.clone() {
            if !schema_names.contains(&schema_name) {
                schema_names.push(schema_name);
            }
        }
        records.push(RecordSource::Table(table));
    }
    if records.is_empty() {
        return Err(format!(
            "The input source {} names no input source of its own, so the run has no \
             records to read for it.",
            source.input_source_arn
        ));
    }
    Ok(InputSourceRecords {
        role: role.or_else(|| Some(namespace.r#type.clone())),
        schema_names,
        records,
    })
}

/// One Glue table a run reads, reported against `namespace` — the `inputSourceARN` the
/// WORKFLOW names, which is what a mapping records as the namespace a record came from.
fn glue_source(
    table_arn: &str,
    namespace: &str,
    store: &State,
    schema_name: Option<&str>,
) -> Result<matching_run::SourceRead, String> {
    let Some((account, database, table)) = matching_run::glue_table_arn_parts(table_arn) else {
        return Err(format!(
            "The input source {table_arn} does not name an AWS Glue table, which is \
             where an ID mapping job reads its records."
        ));
    };
    Ok(matching_run::SourceRead {
        input_source_arn: namespace.to_string(),
        catalog_id: ::service_com_amazonaws_glue_awsglue::state::resolve_catalog_id(Some(&account)),
        database,
        table,
        // An ID mapping workflow's input source models no `applyNormalization`
        // (`smithy_query(query="shape",shape="IdMappingWorkflowInputSource")`), so a
        // record is compared as it stands.
        normalize: false,
        // "`UNIQUE_ID`" is the `SchemaAttributeType` of the attribute that identifies a
        // record (`smithy_query(query="shape",shape="SchemaInputAttribute")`), so the
        // column of that name carries the `sourceId` or `targetId` a mapping records.
        unique_id_field: schema_name
            .and_then(|schema_name| store.schema_mappings.get(schema_name))
            .and_then(|schema| {
                schema
                    .mapped_input_fields
                    .iter()
                    .find(|attribute| attribute.r#type == matching_run::UNIQUE_ID_ATTRIBUTE_TYPE)
                    .map(|attribute| attribute.field_name.clone())
            }),
    })
}

/// What one run produced: the terminal state it reached, and the ID mapping table the
/// workflow holds afterwards — `None` for a run that changed no mapping.
#[derive(Debug, Clone)]
pub struct RunResult {
    /// The terminal status, metrics and failure reason the run reached.
    pub outcome: JobOutcome<IdMappingJobMetrics>,
    /// The table to store against the workflow, when this run changed it.
    pub table: Option<IdMappingTable>,
}

/// Perform `plan`: read every input table, resolve each source record to the target
/// record the rules map it to, write the ID mapping table — and answer the terminal
/// state that reached, with the table the workflow holds afterwards.
///
/// Awaited with NO store guard held: the catalog read and the object reads and writes go
/// through the shared engine and the in-process callback, and the result is recorded
/// against the job afterwards.
pub async fn perform<Eng: ::std::marker::Send + ::std::marker::Sync + 'static>(
    engine: &Eng,
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    plan: &RunPlan,
) -> RunResult {
    let run = match plan {
        RunPlan::Ready(run) => run,
        // Nothing was read and nothing changed, which is what this reports: the
        // deletion requests such a run processes are the ones the workflow holds, and it
        // holds none.
        RunPlan::DeleteOnly(existing) => {
            return RunResult {
                outcome: JobOutcome::succeeded(delete_only_metrics(existing)),
                table: None,
            }
        }
        RunPlan::Unperformable(reason) => return failed(reason.clone()),
    };

    let client = matching_run::s3_client(ctx, region);
    // The source records are read first, so everything from `source_count` on is a
    // target record. The rows are counted PER SIDE — the counts a job reports are the
    // source side's (see [`run_metrics`]) — while the bytes read and held are one budget
    // for the whole run.
    let mut records: Vec<RunRecord> = Vec::new();
    let mut budget = RunBudget::default();
    let mut source_counts = SideCounts::default();
    let mut target_counts = SideCounts::default();
    if let Err(reason) = read_side(
        engine,
        &client,
        &run.sources,
        &mut records,
        &mut source_counts,
        &mut budget,
    )
    .await
    {
        return failed(reason);
    }
    let source_count = records.len();
    if let Err(reason) = read_side(
        engine,
        &client,
        &run.targets,
        &mut records,
        &mut target_counts,
        &mut budget,
    )
    .await
    {
        return failed(reason);
    }
    let (sources, targets) = records.split_at(source_count);

    let resolved = map_records(sources, targets, &run.rules, run.one_source_to_one_target);
    let merged = merged_table(&run.existing, resolved, &run.job_type);
    if merged.len() > MAX_ID_MAPPINGS_PER_WORKFLOW {
        return failed(too_many_mappings(merged.len()));
    }

    // What the run WRITES: the whole table for a batch run, and only the mappings that
    // are new or changed for an incremental one.
    let written: Vec<&IdMapping> = if run.job_type == job_type::INCREMENTAL {
        merged
            .iter()
            .filter(|(key, mapping)| run.existing.get(*key) != Some(*mapping))
            .map(|(_, mapping)| mapping)
            .collect()
    } else {
        merged.values().collect()
    };
    let document = match output_document(&written) {
        Ok(document) => document,
        Err(reason) => return failed(reason),
    };
    let Some((bucket, prefix)) = matching_run::s3_location(&run.output_s3_path) else {
        return failed(format!(
            "The output path {} does not name an S3 location.",
            run.output_s3_path
        ));
    };
    let key = matching_run::output_key(
        &prefix,
        &run.workflow_name,
        &run.job_id,
        &super::new_write_job_id(),
    );
    if let Err(reason) = matching_run::write_object(&client, &bucket, &key, document).await {
        return failed(reason);
    }

    RunResult {
        outcome: JobOutcome::succeeded(run_metrics(&source_counts, &run.existing, &merged)),
        table: Some(merged),
    }
}

/// The result of a run that could not be performed: `FAILED` with `reason`, and no
/// table to store — nothing was mapped.
fn failed(reason: String) -> RunResult {
    RunResult {
        outcome: JobOutcome::failed(reason),
        table: None,
    }
}

/// How many rows ONE side of a run contributed, and how many of them could not be read
/// as records of their table.
#[derive(Debug, Default)]
struct SideCounts {
    rows: usize,
    not_processed: usize,
}

/// What the whole run has read, against which the run-wide bounds are enforced — both
/// sides together, because both are held at once.
#[derive(Debug, Default)]
struct RunBudget {
    /// The object bytes read, against which [`matching_run::MAX_RUN_INPUT_BYTES`] is
    /// enforced.
    read_bytes: usize,
    /// What the records read so far COST to hold, which the record reader caps.
    held_bytes: usize,
}

/// Read every record of ONE side of the run into `records`, or answer the reason the run
/// could not.
///
/// Each kind of input source is read where its records live: a Glue table is resolved
/// against the catalog and read out of Amazon S3, and the records a matching workflow has
/// processed are already in hand, taken from the store under the lock the plan was made
/// under. Both go through the same budget, so what the run holds is bounded however the
/// side is configured.
async fn read_side<Eng: ::std::marker::Send + ::std::marker::Sync + 'static>(
    engine: &Eng,
    client: &::aws_sdk_s3::Client,
    side: &[RecordSource],
    records: &mut Vec<RunRecord>,
    counts: &mut SideCounts,
    budget: &mut RunBudget,
) -> Result<(), String> {
    let sources: Vec<matching_run::SourceRead> =
        side.iter().filter_map(RecordSource::table).cloned().collect();
    let tables = matching_run::input_tables(engine, &sources)?;
    read_tables(client, &tables, records, counts, budget).await?;
    for processed in side.iter().filter_map(RecordSource::processed) {
        for record in processed {
            if records.len() == matching_run::MAX_RUN_RECORDS {
                return Err(too_many_records());
            }
            counts.rows = counts.rows.saturating_add(1);
            records.push(record.clone());
        }
    }
    Ok(())
}

/// The reason a run fails for more records than [`matching_run::MAX_RUN_RECORDS`].
fn too_many_records() -> String {
    format!(
        "The workflow's input sources hold more than the {} records this emulator maps \
         in one job run.",
        matching_run::MAX_RUN_RECORDS
    )
}

/// Read every record of `tables` into `records`, or answer the reason the run could not.
async fn read_tables(
    client: &::aws_sdk_s3::Client,
    tables: &[matching_run::TableRead],
    records: &mut Vec<RunRecord>,
    counts: &mut SideCounts,
    budget: &mut RunBudget,
) -> Result<(), String> {
    for table in tables {
        for key in matching_run::object_keys(client, table).await? {
            let bytes = matching_run::read_object(client, &table.bucket, &key).await?;
            budget.read_bytes = budget.read_bytes.saturating_add(bytes.len());
            if budget.read_bytes > matching_run::MAX_RUN_INPUT_BYTES {
                return Err(matching_run::run_input_too_large());
            }
            let counted =
                matching_run::read_table_records(&bytes, table, records, &mut budget.held_bytes)?;
            counts.rows = counts.rows.saturating_add(counted.rows);
            counts.not_processed = counts.not_processed.saturating_add(counted.not_processed);
        }
    }
    Ok(())
}

/// The identity a record is mapped under: its schema's `UNIQUE_ID` value, and `None`
/// for a record that carries none — such a record has no `sourceId` or `targetId` to
/// record, so it takes no part in a mapping.
fn record_id(record: &RunRecord) -> Option<&str> {
    record
        .unique_id
        .as_deref()
        .filter(|unique_id| !unique_id.is_empty())
}

/// Resolve each source record to the target record the rules map it to, in source
/// order.
///
/// "Two records are considered to match according to this rule if all of the
/// `MatchingKeys` match" (`smithy_query(query="shape",shape="Rule")`), and the rules are
/// walked in the order the workflow declares them, so a source record is mapped by the
/// FIRST of its rules that reaches a target record — and to at most one target, because
/// all `sourceIds` resolve to one `targetId`. Under
/// [`ONE_SOURCE_TO_ONE_TARGET`] a target record that another source record already
/// resolved to is passed over.
///
/// The cost is linear in the records per rule: each rule's target values are indexed
/// once rather than compared record against record.
fn map_records(
    sources: &[RunRecord],
    targets: &[RunRecord],
    rules: &[ResolvedRule],
    one_source_to_one_target: bool,
) -> Vec<IdMapping> {
    let indexed: Vec<HashMap<Vec<String>, Vec<usize>>> = rules
        .iter()
        .map(|rule| {
            let mut index: HashMap<Vec<String>, Vec<usize>> = HashMap::new();
            for (position, target) in targets.iter().enumerate() {
                if record_id(target).is_none() {
                    continue;
                }
                if let Some(values) =
                    State::rule_values(&rule.fields, &target.attributes, target.normalize)
                {
                    index.entry(values).or_default().push(position);
                }
            }
            index
        })
        .collect();

    let mut taken: Vec<bool> = vec![false; targets.len()];
    let mut mappings: Vec<IdMapping> = Vec::new();
    for source in sources {
        let Some(source_id) = record_id(source) else {
            continue;
        };
        for (rule, index) in rules.iter().zip(&indexed) {
            let Some(values) = State::rule_values(&rule.fields, &source.attributes, source.normalize)
            else {
                continue;
            };
            let Some(candidates) = index.get(&values) else {
                continue;
            };
            let mapped = candidates.iter().copied().find(|position| {
                let Some(target) = targets.get(*position) else {
                    return false;
                };
                if one_source_to_one_target && taken.get(*position).copied().unwrap_or(true) {
                    return false;
                }
                // A record never resolves to ITSELF, which is what a workflow naming one
                // input source as both sides would otherwise produce.
                !(target.input_source_arn == source.input_source_arn
                    && record_id(target) == Some(source_id))
            });
            let Some(position) = mapped else {
                continue;
            };
            let Some(target) = targets.get(position) else {
                continue;
            };
            let Some(target_id) = record_id(target) else {
                continue;
            };
            if let Some(slot) = taken.get_mut(position) {
                *slot = true;
            }
            mappings.push(IdMapping {
                source_namespace: source.input_source_arn.clone(),
                source_id: source_id.to_string(),
                target_namespace: target.input_source_arn.clone(),
                target_id: target_id.to_string(),
                rule_name: rule.rule_name.clone(),
            });
            break;
        }
    }
    mappings
}

/// The table the workflow holds after this run: what it resolved, merged into what
/// earlier runs mapped as the run's `jobType` defines.
///
/// An `INCREMENTAL` run keeps what earlier runs mapped and re-maps only what it
/// resolved; every other type processes the input "regardless of previous job runs", so
/// the table it resolved IS the table. A source record is keyed by itself, so
/// re-resolving one replaces its mapping rather than adding a second.
fn merged_table(
    existing: &IdMappingTable,
    resolved: Vec<IdMapping>,
    job_type: &str,
) -> IdMappingTable {
    let mut merged = if job_type == job_type::INCREMENTAL {
        existing.clone()
    } else {
        IdMappingTable::new()
    };
    for mapping in resolved {
        merged.insert(
            (mapping.source_namespace.clone(), mapping.source_id.clone()),
            mapping,
        );
    }
    merged
}

/// The ID mapping table as the written object holds it: the header, then one row per
/// mapping.
fn output_document(mappings: &[&IdMapping]) -> Result<Vec<u8>, String> {
    let mut writer = ::csv::WriterBuilder::new()
        .delimiter(matching_run::CSV_DELIMITER)
        .from_writer(Vec::new());
    writer
        .write_record([
            SOURCE_NAMESPACE_COLUMN,
            SOURCE_ID_COLUMN,
            TARGET_NAMESPACE_COLUMN,
            TARGET_ID_COLUMN,
            MATCH_RULE_COLUMN,
        ])
        .map_err(|error| format!("The job's ID mapping table header could not be written: {error}"))?;
    for mapping in mappings {
        writer
            .write_record([
                &mapping.source_namespace,
                &mapping.source_id,
                &mapping.target_namespace,
                &mapping.target_id,
                &mapping.rule_name,
            ])
            .map_err(|error| {
                format!("The job's ID mapping table rows could not be written: {error}")
            })?;
        // The encoded size is checked as it grows rather than after the whole document
        // is built, so the bound caps what is allocated.
        if writer.get_ref().len() > matching_run::MAX_OUTPUT_BYTES {
            return Err(matching_run::output_too_large());
        }
    }
    let document = writer
        .into_inner()
        .map_err(|error| format!("The job's ID mapping table could not be completed: {error}"))?;
    if document.len() > matching_run::MAX_OUTPUT_BYTES {
        return Err(matching_run::output_too_large());
    }
    Ok(document)
}

/// The records of a table, as [`participants`] reports them: each record's
/// `(namespace, id)`.
type Records<'a> = BTreeSet<(&'a str, &'a str)>;

/// The records taking part in `table` as sources, and as targets.
fn participants(table: &IdMappingTable) -> (Records<'_>, Records<'_>) {
    let mut sources: Records<'_> = BTreeSet::new();
    let mut targets: Records<'_> = BTreeSet::new();
    for mapping in table.values() {
        sources.insert((
            mapping.source_namespace.as_str(),
            mapping.source_id.as_str(),
        ));
        targets.insert((
            mapping.target_namespace.as_str(),
            mapping.target_id.as_str(),
        ));
    }
    (sources, targets)
}

/// What a performed run counted, as the modelled `IdMappingJobMetrics`.
///
/// Every count comes from what the run actually did. The records COUNTED are the SOURCE
/// side's: `inputRecords` is "the total number of records that were input for
/// processing" and "the `SOURCE` contains configurations for `sourceId` data that will be
/// processed in an ID mapping workflow"
/// (`smithy_query(query="shape",shape="IdMappingWorkflowInputSource")`), so the records
/// being processed are the ones being mapped, not the target records they resolve to.
/// `totalRecordsProcessed` is the rows of that side read as records of their table and
/// `recordsNotProcessed` the rows that could not be.
///
/// The MAPPED counts come from the DIFFERENCE between the mappings the workflow held and
/// the ones it holds now — `totalMapped*` are the records taking part in the table after
/// the run, `newMapped*` the ones that were not taking part before, and `mapped*Removed`
/// the ones that no longer are.
///
/// `uniqueRecordsLoaded`, `newUniqueRecordsLoaded` and `deleteRecordsProcessed` are
/// reported by no run: the first two are de-duplicated counts of every record loaded
/// across runs rather than of the mappings, which this service does not keep a per-record
/// history of, and the third counts records marked for deletion in the input, a marker
/// this run reads none of. An absent member reports nothing rather than a count nothing
/// produced.
fn run_metrics(
    counts: &SideCounts,
    existing: &IdMappingTable,
    merged: &IdMappingTable,
) -> IdMappingJobMetrics {
    let (held_sources, held_targets) = participants(existing);
    let (sources, targets) = participants(merged);
    let new_sources = sources.difference(&held_sources).count();
    let new_targets = targets.difference(&held_targets).count();
    let removed_sources = held_sources.difference(&sources).count();
    let removed_targets = held_targets.difference(&targets).count();
    IdMappingJobMetrics {
        input_records: counted(counts.rows),
        total_records_processed: counted(counts.rows.saturating_sub(counts.not_processed)),
        records_not_processed: counted(counts.not_processed),
        delete_records_processed: None,
        total_mapped_records: counted(sources.len().saturating_add(targets.len())),
        total_mapped_source_records: counted(sources.len()),
        total_mapped_target_records: counted(targets.len()),
        unique_records_loaded: None,
        new_mapped_records: counted(new_sources.saturating_add(new_targets)),
        new_mapped_source_records: counted(new_sources),
        new_mapped_target_records: counted(new_targets),
        new_unique_records_loaded: None,
        mapped_records_removed: counted(removed_sources.saturating_add(removed_targets)),
        mapped_source_records_removed: counted(removed_sources),
        mapped_target_records_removed: counted(removed_targets),
    }
}

/// What a `DELETE_ONLY` run counted: nothing was read, nothing was mapped and nothing
/// was removed, so every count of the work is zero — and the table the run left alone
/// is what the `totalMapped*` members report, because those are what the workflow holds
/// rather than what this run did.
fn delete_only_metrics(existing: &IdMappingTable) -> IdMappingJobMetrics {
    let (sources, targets) = participants(existing);
    IdMappingJobMetrics {
        input_records: Some(0),
        total_records_processed: Some(0),
        records_not_processed: Some(0),
        delete_records_processed: Some(0),
        total_mapped_records: counted(sources.len().saturating_add(targets.len())),
        total_mapped_source_records: counted(sources.len()),
        total_mapped_target_records: counted(targets.len()),
        unique_records_loaded: None,
        new_mapped_records: Some(0),
        new_mapped_source_records: Some(0),
        new_mapped_target_records: Some(0),
        new_unique_records_loaded: None,
        mapped_records_removed: Some(0),
        mapped_source_records_removed: Some(0),
        mapped_target_records_removed: Some(0),
    }
}

/// A count as the modelled `IdMappingJobMetrics` carries it. Every count is bounded by
/// the records one run reads, so the conversion cannot fail; it is written without a
/// panic so a run stays total.
fn counted(value: usize) -> Option<i32> {
    i32::try_from(value).ok()
}

/// The reason a run fails for a table larger than [`MAX_ID_MAPPINGS_PER_WORKFLOW`].
fn too_many_mappings(held: usize) -> String {
    format!(
        "The run resolved {held} mappings, more than the {MAX_ID_MAPPINGS_PER_WORKFLOW} \
         this emulator holds for one ID mapping workflow."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One record of a run, under `namespace`, with `id` as its `UNIQUE_ID` value.
    fn record(namespace: &str, id: &str, attributes: &[(&str, &str)]) -> RunRecord {
        RunRecord {
            input_source_arn: namespace.to_string(),
            unique_id: Some(id.to_string()),
            normalize: false,
            attributes: attributes
                .iter()
                .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
                .collect(),
        }
    }

    /// A rule comparing one field.
    fn rule(name: &str, field: &str) -> ResolvedRule {
        ResolvedRule {
            rule_name: name.to_string(),
            fields: vec![vec![field.to_string()]],
        }
    }

    /// A source record resolves to the target record its first applicable rule reaches,
    /// and a source record no rule reaches resolves to nothing.
    #[test]
    fn a_source_record_resolves_to_the_target_its_first_rule_reaches() {
        let sources = vec![
            record("source", "s1", &[("email", "ada@example.com")]),
            record("source", "s2", &[("email", "nobody@example.com")]),
        ];
        let targets = vec![record("target", "t1", &[("email", "ada@example.com")])];
        let mappings = map_records(&sources, &targets, &[rule("email", "email")], false);
        assert_eq!(
            mappings.len(),
            1,
            "case one source mapped, one unmapped: expected 1 mapping, got {mappings:?}"
        );
        let mapping = &mappings[0];
        assert_eq!(
            (
                mapping.source_id.as_str(),
                mapping.target_id.as_str(),
                mapping.rule_name.as_str()
            ),
            ("s1", "t1", "email"),
            "case one source mapped: expected s1 -> t1 by rule email, got {mapping:?}"
        );
    }

    /// `ONE_SOURCE_TO_ONE_TARGET` lets one target record take one source record;
    /// `MANY_SOURCE_TO_ONE_TARGET` lets it take every source record that reaches it.
    #[test]
    fn the_record_matching_model_decides_how_many_sources_one_target_takes() {
        let sources = vec![
            record("source", "s1", &[("email", "ada@example.com")]),
            record("source", "s2", &[("email", "ada@example.com")]),
        ];
        let targets = vec![record("target", "t1", &[("email", "ada@example.com")])];
        let rules = [rule("email", "email")];
        for (case, one_to_one, expected) in [
            ("MANY_SOURCE_TO_ONE_TARGET", false, 2),
            (ONE_SOURCE_TO_ONE_TARGET, true, 1),
        ] {
            let mappings = map_records(&sources, &targets, &rules, one_to_one);
            assert_eq!(
                mappings.len(),
                expected,
                "case {case:?}: expected {expected} mapping(s) of two sources onto one \
                 target, got {mappings:?}"
            );
        }
    }

    /// A batch run's table is what IT resolved; an incremental run's keeps what earlier
    /// runs mapped and replaces only the source records it resolved again.
    #[test]
    fn the_job_type_decides_what_the_stored_table_keeps() {
        let held = IdMapping {
            source_namespace: "source".to_string(),
            source_id: "s1".to_string(),
            target_namespace: "target".to_string(),
            target_id: "t1".to_string(),
            rule_name: "email".to_string(),
        };
        let existing: IdMappingTable = [(("source".to_string(), "s1".to_string()), held)]
            .into_iter()
            .collect();
        let resolved = IdMapping {
            source_namespace: "source".to_string(),
            source_id: "s2".to_string(),
            target_namespace: "target".to_string(),
            target_id: "t2".to_string(),
            rule_name: "phone".to_string(),
        };
        for (case, job_type, expected) in [
            ("an incremental run adds to the table", job_type::INCREMENTAL, 2),
            ("a batch run replaces it", job_type::BATCH, 1),
        ] {
            let merged = merged_table(&existing, vec![resolved.clone()], job_type);
            assert_eq!(
                merged.len(),
                expected,
                "case {case:?}: expected {expected} mapping(s) in the stored table, got \
                 {merged:?}"
            );
        }
    }

    /// The counts are the DIFFERENCE between the table the workflow held and the one it
    /// holds: a batch run that dropped a mapping reports it removed, and the records of
    /// a mapping it resolved for the first time as new.
    #[test]
    fn the_metrics_count_what_the_table_gained_and_lost() {
        let existing: IdMappingTable = [(
            ("source".to_string(), "s1".to_string()),
            IdMapping {
                source_namespace: "source".to_string(),
                source_id: "s1".to_string(),
                target_namespace: "target".to_string(),
                target_id: "t1".to_string(),
                rule_name: "email".to_string(),
            },
        )]
        .into_iter()
        .collect();
        let merged = merged_table(
            &existing,
            vec![IdMapping {
                source_namespace: "source".to_string(),
                source_id: "s2".to_string(),
                target_namespace: "target".to_string(),
                target_id: "t2".to_string(),
                rule_name: "email".to_string(),
            }],
            job_type::BATCH,
        );
        let totals = SideCounts {
            rows: 5,
            not_processed: 2,
        };
        let metrics = run_metrics(&totals, &existing, &merged);
        assert_eq!(
            (
                metrics.input_records,
                metrics.total_records_processed,
                metrics.records_not_processed,
                metrics.total_mapped_source_records,
                metrics.new_mapped_source_records,
                metrics.mapped_source_records_removed,
            ),
            (Some(5), Some(3), Some(2), Some(1), Some(1), Some(1)),
            "case a batch run that replaced one mapping with another: got {metrics:?}"
        );
    }
}
