// SPDX-License-Identifier: CC0-1.0

//! A shape this crate DECLARES ITSELF is the only declaration of it in the
//! crate, so every shape that HOLDS it resolves that one.
//!
//! The rule under test: where the wire needs a member or an entry ordering the
//! declaration rendered from the model cannot carry, this crate declares that
//! shape in its own source, and the module rendered from the model declares every
//! shape several operations reach EXCEPT that one — with a note in its place — so
//! the holders rendered there resolve it through their own `use super::*`. One
//! declaration per shape is what makes the deviation reach the document an
//! operation writes.
//!
//! Three deviations this service carries, and the holders they reach through:
//!
//! * an access point summary reports what KIND of access point it is, a member
//!   the model does not declare on the shape — held by the two listings;
//! * a job's caller-supplied maps are held in an ORDERED map, so two reads of one
//!   unchanged job report the same document — held by the job's action, by the
//!   copy action's object metadata, and through them by the job descriptor;
//! * a Storage Lens group's object-size and object-age bounds are each absent
//!   until a document carries them, where the model defaults them to 0 — held by
//!   the group's filter, by the two logical operators the filter joins conditions
//!   with, and through them by the group.
//!
//! The rows of the first table below differ along what the rule generalises
//! over: which holder carries the shape, how deep below the response root it
//! sits, how many entries it carries, and the order they arrived in. The other
//! two tests pin the rule itself against the model and this crate's own source: a
//! refresh that declares one of these shapes in a rendered module again, or that
//! moves a member of one, fails here by name rather than by quietly changing a
//! document.
//!
//! What each deviation reaches the WIRE as, end to end over HTTP, is driven by
//! the suites that own those operations rather than restated here:
//! `access_point_reads_and_refusals` (every listing entry carries the access
//! point's type), `storage_lens_group_absent_bounds` (a bound no document carried
//! is reported by no read, below the filter and below each of its two operators)
//! and `batch_job_user_map_order` (the two map shapes themselves). Each of those
//! passes only while this rule holds.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use service_com_amazonaws_s3control_awss3controlservicev20180820::ops::types::{
    DescribeJobOutput, JobDescriptor, JobOperation, LambdaInvokeOperation, MatchObjectAge,
    MatchObjectSize, S3CopyObjectOperation, S3ObjectMetadata,
};

use crate::access_point_listing_member_declaration::member_elements;
use crate::batch_job_user_map_order::{entries_of, map_cases, written_document, MapCase};
use crate::storage_lens_group_bound_declaration::{members_of, snapshot};

// ---------------------------------------------------------------------------
// The caller-supplied maps, under the holders a job document reaches them by
// ---------------------------------------------------------------------------

/// Assert `document` carries exactly the entries `case` holds, in key order, as
/// the wrapped-map layout `<entry><key>…</key><value>…</value></entry>`.
fn assert_entries_in_key_order(name: &str, document: &str, case: &MapCase) {
    let written = entries_of(name, document);
    assert_eq!(
        written,
        case.expected(),
        "case {name:?}: expected the entries written in key order, got {written:?} in {document}"
    );
}

#[test]
fn a_job_document_writes_its_caller_supplied_maps_in_key_order() {
    // The rows are the sibling suite's own, which pins the two map shapes
    // themselves; what is under test here is the same ordering one and two levels
    // UP, through the shapes rendered from the model that hold them.
    for case in map_cases() {
        let row = case.case;
        let entries = case.map();

        // The arguments a `LambdaInvoke` job hands every task, under the job's
        // own action.
        let action = JobOperation {
            lambda_invoke: Some(LambdaInvokeOperation {
                function_arn: Some(
                    "arn:aws:lambda:us-west-2:000000000000:function:transform".into(),
                ),
                invocation_schema_version: Some("2.0".into()),
                user_arguments: Some(entries.clone()),
            }),
            ..JobOperation::default()
        };
        let name = format!("{row}, under the job's action");
        let document = written_document(&name, &JobOperation::SCHEMA, &action);
        assert_entries_in_key_order(&name, &document, &case);

        // The same action one step deeper: the descriptor `DescribeJob` reports a
        // stored job as.
        let described = DescribeJobOutput {
            job: Some(JobDescriptor {
                job_id: Some("00000000-0000-4000-8000-000000000000".into()),
                operation: Some(action.clone()),
                ..JobDescriptor::default()
            }),
        };
        let name = format!("{row}, under the job descriptor");
        let document = written_document(&name, &DescribeJobOutput::SCHEMA, &described);
        assert_entries_in_key_order(&name, &document, &case);

        // The metadata a copy job writes on the objects it creates, under the
        // copy action that carries it.
        let copy = S3CopyObjectOperation {
            target_resource: Some("arn:aws:s3:::destination".into()),
            new_object_metadata: Some(S3ObjectMetadata {
                content_type: Some("text/csv".into()),
                user_metadata: Some(entries.clone()),
                ..S3ObjectMetadata::default()
            }),
            ..S3CopyObjectOperation::default()
        };
        let name = format!("{row}, under the copy action");
        let document = written_document(&name, &S3CopyObjectOperation::SCHEMA, &copy);
        assert_entries_in_key_order(&name, &document, &case);

        let copy_job = JobOperation {
            s3_put_object_copy: Some(copy),
            ..JobOperation::default()
        };
        let name = format!("{row}, under a copy job's action");
        let document = written_document(&name, &JobOperation::SCHEMA, &copy_job);
        assert_entries_in_key_order(&name, &document, &case);
    }
}

// ---------------------------------------------------------------------------
// The rule itself: a shape this crate declares is declared nowhere else, and
// writes the members the model declares
// ---------------------------------------------------------------------------

/// This service's namespace, the prefix of every shape id below.
const NAMESPACE: &str = "com.amazonaws.s3control";

/// The marker a type module rendered from the model carries. A module without it
/// is this crate's own: a model refresh neither rewrites nor deletes it.
const RENDERED_MARKER: &str = "@generated";

/// One type module: its file name, and the shape ids it declares.
struct TypeModule {
    file: String,
    rendered: bool,
    declares: BTreeSet<String>,
}

/// The shape ids one module declares: the id named by a `shape = …` or
/// `union_for = …` derive, and the id given as the shape argument of the
/// schema-and-codec macro a shape with an unmodelled member is declared through.
///
/// Read line by line, as every type module here is written and as `rustfmt`
/// keeps them: the derive's attribute and the macro's shape argument each sit on
/// one line. A line commented out with `//` or continuing a `//!` block is
/// skipped, so a shape a note merely MENTIONS — which is exactly what a rendered
/// module carries in place of an omitted shape — is not read as a declaration.
fn declared_shapes(text: &str) -> BTreeSet<String> {
    let quoted = format!("\"{NAMESPACE}#");
    let mut declared = BTreeSet::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("//") || trimmed.starts_with('*') {
            continue;
        }
        let is_derive = trimmed.contains("shape = \"") || trimmed.contains("union_for = \"");
        let is_macro_argument = trimmed.starts_with(&quoted) && trimmed.ends_with("\",");
        if !is_derive && !is_macro_argument {
            continue;
        }
        let Some(start) = trimmed.find(&quoted) else {
            continue;
        };
        let after = &trimmed[start + 1..];
        let Some(end) = after.find('"') else { continue };
        declared.insert(after[..end].to_string());
    }
    declared
}

/// Every module under `src/ops/types/`, classified and with its declarations.
fn type_modules() -> Vec<TypeModule> {
    let directory = concat!(env!("CARGO_MANIFEST_DIR"), "/src/ops/types");
    let mut modules = Vec::new();
    let entries = std::fs::read_dir(directory)
        .unwrap_or_else(|error| panic!("the type modules read back: {error}"));
    for entry in entries {
        let path = entry
            .unwrap_or_else(|error| panic!("a type module entry reads back: {error}"))
            .path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("{} reads back: {error}", path.display()));
        modules.push(TypeModule {
            file: path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .to_string(),
            rendered: text.contains(RENDERED_MARKER),
            declares: declared_shapes(&text),
        });
    }
    assert!(
        modules.iter().any(|module| module.rendered)
            && modules.iter().any(|module| !module.rendered),
        "expected both rendered and locally declared type modules, got {:?}",
        modules.iter().map(|module| &module.file).collect::<Vec<_>>()
    );
    assert!(
        modules
            .iter()
            .filter(|module| module.rendered)
            .any(|module| !module.declares.is_empty()),
        "expected the rendered modules to declare shapes — if none is read here, the \
         declarations below are compared against nothing"
    );
    modules
}

/// One map entry, so a map member is written at all: what the member-list test
/// below is about is which members the document carries, not what a map holds.
fn one_entry() -> BTreeMap<String, String> {
    BTreeMap::from([("only".to_string(), "x".to_string())])
}

/// The members the model declares for one shape, in declaration order — the
/// order the codec writes them in, each member's index being its position in
/// that list. Read through the sibling suite's loader, which the overlay
/// declaration is pinned against the same way.
fn model_members(shapes: &Map<String, Value>, shape_id: &str) -> Vec<String> {
    members_of(shape_id, shapes, shape_id)
        .into_iter()
        .map(|(member, _target)| member)
        .collect()
}

#[test]
fn no_module_rendered_from_the_model_declares_a_shape_this_crate_declares_itself() {
    let modules = type_modules();

    // One declaration per shape is the whole rule: a shape declared in a rendered
    // module too would be the one every holder rendered beside it resolves, and
    // the deviation this crate declares would reach no document — which is what a
    // model refresh does unless the rendered module omits it.
    let local: BTreeSet<(&String, &String)> = modules
        .iter()
        .filter(|module| !module.rendered)
        .flat_map(|module| {
            module
                .declares
                .iter()
                .map(move |shape_id| (shape_id, &module.file))
        })
        .collect();
    assert!(
        !local.is_empty(),
        "expected this crate to declare shapes of its own, got none"
    );

    for (shape_id, file) in &local {
        for rendered in modules.iter().filter(|module| module.rendered) {
            assert!(
                !rendered.declares.contains(*shape_id),
                "{shape_id} is declared both in src/ops/types/{file}, this crate's own, and in \
                 src/ops/types/{}, which is rendered from the model: the rendered module must \
                 omit it — with a note in its place — or every holder rendered there resolves \
                 the rendered declaration instead",
                rendered.file
            );
        }
    }
}

#[test]
fn each_local_declaration_writes_the_members_the_model_declares() {
    let shapes = snapshot();

    // Every member of every shape this crate declares itself is set, so the
    // document each one is written to carries them all: what is under test is the
    // member list and its order, which a hand-maintained declaration is what
    // could fall behind the model — a member added, renamed or reordered upstream
    // fails here rather than silently going unreported.
    //
    // The member names are read off the model and the document, so nothing is
    // restated here and no spelling rule is re-derived. `AccessPoint`, the fifth
    // shape, is pinned the same way by the sibling suite
    // `access_point_listing_member_declaration`, which also covers the one member
    // the wire carries beyond the model's list.
    let rows: Vec<(&str, String)> = vec![
        (
            "LambdaInvokeOperation",
            written_document(
                "LambdaInvokeOperation",
                &LambdaInvokeOperation::SCHEMA,
                &LambdaInvokeOperation {
                    function_arn: Some("arn:aws:lambda:us-west-2:000000000000:function:f".into()),
                    invocation_schema_version: Some("2.0".into()),
                    user_arguments: Some(one_entry()),
                },
            ),
        ),
        (
            "S3ObjectMetadata",
            written_document(
                "S3ObjectMetadata",
                &S3ObjectMetadata::SCHEMA,
                &S3ObjectMetadata {
                    cache_control: Some("max-age=60".into()),
                    content_disposition: Some("inline".into()),
                    content_encoding: Some("gzip".into()),
                    content_language: Some("en".into()),
                    user_metadata: Some(one_entry()),
                    content_length: Some(11),
                    content_md5: Some("Q2hlY2tTdW0=".into()),
                    content_type: Some("text/csv".into()),
                    http_expires_date: Some(::aws_smithy_types::DateTime::from_secs(1)),
                    requester_charged: true,
                    sse_algorithm: Some("AES256".into()),
                },
            ),
        ),
        (
            "MatchObjectAge",
            written_document(
                "MatchObjectAge",
                &MatchObjectAge::SCHEMA,
                &MatchObjectAge {
                    days_greater_than: Some(1),
                    days_less_than: Some(2),
                },
            ),
        ),
        (
            "MatchObjectSize",
            written_document(
                "MatchObjectSize",
                &MatchObjectSize::SCHEMA,
                &MatchObjectSize {
                    bytes_greater_than: Some(1024),
                    bytes_less_than: Some(2048),
                },
            ),
        ),
    ];

    for (name, document) in rows {
        let shape_id = format!("{NAMESPACE}#{name}");
        let expected = model_members(&shapes, &shape_id);
        assert!(
            !expected.is_empty(),
            "case {name:?}: the model declares members to compare against, got none"
        );
        let written = member_elements(&document);
        assert_eq!(
            written, expected,
            "case {name:?}: expected the declaration to write the members the model declares \
             for {shape_id}, in order, got {written:?} in {document}"
        );
    }
}
