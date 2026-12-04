// SPDX-License-Identifier: CC0-1.0

//! The `com-amazonaws-rekognition-rekognitionservice` service: how it claims requests and how it words the
//! failures the framework hands back.
//!
//! EDIT THIS FILE. It is emitted once with working defaults and is never
//! regenerated, so a choice made here survives adding another service or
//! re-running the generator.
//!
//! `EmulatedService` is what the router mounts (`EmulatedService::new(engine)`).
//! It wraps the generated [`ServiceDefinition`], which carries the model-derived half
//! of this service — its identity, its wire protocol, and its operation routing
//! table — built from the Smithy model at compile time. You do not edit the
//! entry; you edit the behavioral seams below.
//!
//! Five opt-in seams are yours to change; every one defaults to the framework's
//! own behaviour, so an unedited service still routes and answers correctly:
//!
//! - `can_handle` — which requests this service claims. The default matches the
//!   request's resolved route key against this service's signing name. Edit it
//!   for anything the model does not express: a signing name shared by several
//!   services, or routing that keys on the access-key id.
//! - `override_operation` — serve a request the model's routing key cannot name
//!   correctly. This one is edited, and NOT to re-route anything: it serves the
//!   operations whose refusals this service states from the REQUEST through
//!   [`StatedPerOperation`], under the key the generated table itself resolves.
//! - `override_refusal` — how this service words a request the framework refused
//!   before any handler ran. This one is edited: the whole wording is
//!   [`list_element_refusals`], over the tree's shared statement of AWS's envelope.
//!   See the inline note on that method.
//! - `override_routing_error` — how this service words a request that reached it
//!   but named no modeled operation. The default returns `None`, so the entry
//!   renders the protocol-correct default (query -> 400 InvalidAction, awsJson ->
//!   404, …). Return `Some(resp)` to answer in your own envelope if desired.
//! - `override_framework_error` — how this service words a transport-level
//!   failure the orchestrator detects up front (e.g. a malformed `aws-chunked`
//!   body). The default returns `None`, keeping the entry's protocol-correct
//!   rendering. Return `Some(resp)` to reword it if desired.
//!
//! The model-derived half of this service — its identity, wire protocol, routing
//! table, and the default error renderers — lives in the generated `ServiceDefinition`
//! and is reached, not edited, through the one `definition` method below. You
//! do not write it; editing the entry would let this file drift from the model.
//!
//! ## This service's edited seam: how a broken constraint is stated
//!
//! The WORDS of a refusal are [`list_element_refusals`], over the tree's shared renderer, so
//! every path words one refusal the same way. One half of that wording needs the REQUEST — a
//! clause about a COLLECTION member states the collection that member held, which no
//! violation carries — and `override_refusal` is handed the violations alone, so the
//! operations whose input declares such a member are served through [`StatedPerOperation`].

mod list_element_refusals;

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_schema::Schema;
use aws_smithy_schema_server::{ProtocolError, Violation};
use smithy_server_runtime::{
    http, BoxFuture, ErasedOperation, Operation, OperationContext, OperationRoutingTable, Refusal,
    Refused, Service,
};
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, LazyLock};

/// Each shape a constraint-violation path of this service can name a FLOATING-POINT member
/// of, with the path prefix the validating walk reports that shape's members under (the
/// empty string for an operation input's own members).
///
/// This is the LIST of shapes to look in, not a list of members: which of their members are
/// floating point comes from the model
/// (`service_common::validation_message::floating_point_member_paths`). The shapes listed
/// are the ones reachable from an operation's INPUT whose float members declare a `@range`
/// (`smithy_query(query="shape", shape="Percent,SegmentConfidence,MaxPixelThreshold,\
/// MinCoveragePercentage")`: `Percent` 0-100 on the confidence and threshold members,
/// `SegmentConfidence` 50-100 on the segment filters, `MaxPixelThreshold` 0-1 and
/// `MinCoveragePercentage` 0-100 on the black-frame filter, `BoundingBoxHeight` /
/// `BoundingBoxWidth` 0-1 on the word filter), since a float member under no bound can
/// never be the subject of a clause. Codegen emits a member schema WITHOUT its target's own
/// members (`Schema::new_member` takes a shape type and a name), so a NESTED shape is named
/// here under the member path that binds it — the same path for two operations that bind it
/// alike. An operation this model grows, or a float member put under a `@range`, therefore
/// needs a line here; `every_bounded_float_member_is_covered` pins the set against the
/// model.
const VALIDATED_SHAPES: &[(&str, &Schema)] = &[
    ("", crate::ops::types::ASSOCIATE_FACES_INPUT_SCHEMA),
    ("", crate::ops::types::COMPARE_FACES_INPUT_SCHEMA),
    ("", crate::ops::types::DETECT_CUSTOM_LABELS_INPUT_SCHEMA),
    ("", crate::ops::types::DETECT_LABELS_INPUT_SCHEMA),
    ("", crate::ops::types::DETECT_MODERATION_LABELS_INPUT_SCHEMA),
    ("", crate::ops::types::SEARCH_FACES_BY_IMAGE_INPUT_SCHEMA),
    ("", crate::ops::types::SEARCH_FACES_INPUT_SCHEMA),
    ("", crate::ops::types::SEARCH_USERS_BY_IMAGE_INPUT_SCHEMA),
    ("", crate::ops::types::SEARCH_USERS_INPUT_SCHEMA),
    ("", crate::ops::types::START_CONTENT_MODERATION_INPUT_SCHEMA),
    ("", crate::ops::types::START_FACE_SEARCH_INPUT_SCHEMA),
    ("", crate::ops::types::START_LABEL_DETECTION_INPUT_SCHEMA),
    (
        "summarizationAttributes",
        crate::ops::types::PROTECTIVE_EQUIPMENT_SUMMARIZATION_ATTRIBUTES_SCHEMA,
    ),
    // The word filter of both text operations, which bind it under the same member.
    ("filters.wordFilter", crate::ops::types::DETECTION_FILTER_SCHEMA),
    (
        "filters.shotFilter",
        crate::ops::types::START_SHOT_DETECTION_FILTER_SCHEMA,
    ),
    (
        "filters.technicalCueFilter",
        crate::ops::types::START_TECHNICAL_CUE_DETECTION_FILTER_SCHEMA,
    ),
    (
        "filters.technicalCueFilter.blackFrame",
        crate::ops::types::BLACK_FRAME_SCHEMA,
    ),
    (
        "settings.faceSearch",
        crate::ops::types::FACE_SEARCH_SETTINGS_SCHEMA,
    ),
    (
        "settings.connectedHome",
        crate::ops::types::CONNECTED_HOME_SETTINGS_SCHEMA,
    ),
    (
        "settingsForUpdate.connectedHomeForUpdate",
        crate::ops::types::CONNECTED_HOME_SETTINGS_FOR_UPDATE_SCHEMA,
    ),
    (
        "operationsConfig.detectModerationLabels",
        crate::ops::types::MEDIA_ANALYSIS_DETECT_MODERATION_LABELS_CONFIG_SCHEMA,
    ),
    (
        "featureConfig.contentModeration",
        crate::ops::types::CUSTOMIZATION_FEATURE_CONTENT_MODERATION_CONFIG_SCHEMA,
    ),
];

/// The validation paths of the members this service's MODEL types as `float`.
///
/// Built once off the schemas themselves, through the one shared reader of that set
/// (`service_common::validation_message::floating_point_member_paths`), so nothing here
/// names a member: a path is in this set exactly when the model says that member is
/// floating point.
fn floating_point_member_paths() -> &'static BTreeSet<String> {
    static PATHS: LazyLock<BTreeSet<String>> = LazyLock::new(|| {
        service_common::validation_message::floating_point_member_paths(VALIDATED_SHAPES)
    });
    &PATHS
}

/// `violation` with the clause about a FLOATING-POINT member quoting the submitted value
/// the way this service writes one, and everything else untouched.
///
/// A clause states the value it was handed, and the framework renders every numeric leaf
/// with Rust's decimal expansion, which has no way to know the member it is writing is a
/// floating-point one: a whole `101` submitted for a float member reads `101`, where the
/// service writes `101.0`. The rendering is the one shared implementation in
/// `service_common`, so this service cannot drift from the others; which members it applies
/// to comes from the model ([`floating_point_member_paths`]).
fn in_float_value_rendering(violation: &Violation) -> Violation {
    service_common::validation_message::in_float_value_rendering(violation, |path| {
        floating_point_member_paths().contains(path)
    })
}

/// Whether the clause `violation` states must carry NO value: it is about the `@length` of a
/// BLOB member.
///
/// A blob's content is never echoed — a clause that quoted it would hand the caller's own
/// payload back — and the length alone is not a value any caller sent, so AWS states such a
/// clause as `Value at '<member path>' failed to satisfy constraint: …`, naming the member and
/// the modelled limit and nothing else. The validating walk has no text for a blob either and
/// summarises it as `<n> bytes`, which is the one signal available here: the violation carries
/// the constraint that was broken and not the KIND of shape that broke it, so the summary is
/// read through the shared reading of it (`service_common::validation_message::blob_byte_count`)
/// rather than by naming the members this model types as blobs.
fn withholds_blob_value(violation: &Violation) -> bool {
    matches!(
        violation.kind,
        aws_smithy_schema_server::ViolationKind::MinLength(_)
            | aws_smithy_schema_server::ViolationKind::MaxLength(_)
    ) && violation
        .value
        .as_deref()
        .and_then(service_common::validation_message::blob_byte_count)
        .is_some()
}

/// One modelled operation, served so that a request refused before its handler runs is
/// stated the way this service states it — with the COLLECTION a refused member held in hand,
/// which only the request carries.
///
/// Nothing else is re-implemented. A request this wrapper does not refuse is handed to the
/// generated [`ErasedOperation::run`], which owns deserialize -> validate -> handle ->
/// serialize, telemetry and every modelled error. The violations come from the framework's
/// own machinery ([`list_element_refusals::stated_from_request`]), so this cannot refuse a
/// request the framework's own walk would accept, nor accept one it would refuse. The cost is
/// that a request for a wrapped operation is read twice, once here and once in the
/// operation's own sequence, because the framework hands no already-built input to an
/// operation.
struct StatedPerOperation<O> {
    operation: O,
}

impl<O> StatedPerOperation<O> {
    /// Wrap one operation, already constructed from the shared engine.
    fn new(operation: O) -> Self {
        Self { operation }
    }
}

impl<O> ErasedOperation for StatedPerOperation<O>
where
    O: Operation + ErasedOperation,
{
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            // The definition is read, used and dropped inside each statement:
            // `&dyn ErasedServiceDefinition` is not `Sync`, so holding it across the await
            // below would make this future non-`Send`.
            let refused =
                list_element_refusals::stated_from_request::<O>(svc.definition().protocol(), req);
            if let Some((violations, stated)) = refused {
                return svc.definition().refusal_response(
                    ProtocolError::Invalid(violations),
                    Some(stated),
                    req,
                );
            }
            self.operation.run(svc, req, ctx).await
        })
    }

    /// The wrapped operation's modelled auth schemes: wrapping an operation must not change
    /// which schemes sign it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        self.operation.auth_schemes()
    }
}

/// The `com-amazonaws-rekognition-rekognitionservice` emulated service: the generated [`ServiceDefinition`] plus
/// the behavioral seams this file owns.
///
/// Generic over the engine type `Eng` so this file names no concrete engine; the
/// router builds one shared engine and hands it to `new`.
pub struct EmulatedService<Eng: Send + Sync + 'static> {
    entry: crate::ServiceDefinition<Eng>,
    /// The operations whose refusals this service states from the REQUEST, each wrapped in
    /// [`StatedPerOperation`] and keyed by the routing key the protocol resolves — the key
    /// the generated table uses — and built from the SAME shared engine, so a wrapped
    /// operation reads and writes the one store.
    stated: OperationRoutingTable,
}

impl<Eng: Send + Sync + 'static> EmulatedService<Eng> {
    /// Build this service from the shared engine. The engine is threaded into the
    /// generated [`ServiceDefinition`], which constructs each operation from it; the
    /// operation's behaviour lives in that operation's own `impl Operation`.
    pub fn new(engine: Arc<Eng>) -> Self {
        Self {
            stated: stated_per_operation(&engine),
            entry: crate::ServiceDefinition::new(engine),
        }
    }
}

/// Every operation whose input declares a LIST of scalar elements a clause of this service can
/// be stated about — one whose element shape carries a constraint, or one the model bounds by
/// `@length`, directly or inside a structure it nests — served through [`StatedPerOperation`],
/// since those are the only requests whose refusal this layer can state anything more about
/// than the violations alone already say.
///
/// No other request is read twice. The set is read off the model by
/// `every_operation_declaring_a_constrained_list_is_stated` below, so an operation this model
/// grows such a member in fails that test instead of quietly keeping the framework's own
/// clause — and one that loses it is caught the same way, instead of paying for a second read
/// for a clause it can never produce.
fn stated_per_operation<Eng: Send + Sync + 'static>(engine: &Arc<Eng>) -> OperationRoutingTable {
    let mut stated = OperationRoutingTable::new();
    /// Register one operation under its own modelled name.
    macro_rules! stating {
        ($($operation:ty),+ $(,)?) => {
            $(
                stated.add_operation(
                    <$operation as Operation>::NAME,
                    Box::new(StatedPerOperation::new(<$operation>::new(Arc::clone(engine))))
                        as Box<dyn ErasedOperation>,
                );
            )+
        };
    }
    stating!(
        crate::ops::associate_faces::AssociateFaces<Eng>,
        crate::ops::create_stream_processor::CreateStreamProcessor<Eng>,
        crate::ops::delete_faces::DeleteFaces<Eng>,
        crate::ops::describe_project_versions::DescribeProjectVersions<Eng>,
        crate::ops::describe_projects::DescribeProjects<Eng>,
        crate::ops::detect_faces::DetectFaces<Eng>,
        crate::ops::detect_labels::DetectLabels<Eng>,
        crate::ops::detect_moderation_labels::DetectModerationLabels<Eng>,
        crate::ops::detect_protective_equipment::DetectProtectiveEquipment<Eng>,
        crate::ops::disassociate_faces::DisassociateFaces<Eng>,
        crate::ops::index_faces::IndexFaces<Eng>,
        crate::ops::list_dataset_entries::ListDatasetEntries<Eng>,
        crate::ops::list_faces::ListFaces<Eng>,
        crate::ops::start_label_detection::StartLabelDetection<Eng>,
        crate::ops::start_segment_detection::StartSegmentDetection<Eng>,
        crate::ops::untag_resource::UntagResource<Eng>,
        crate::ops::update_stream_processor::UpdateStreamProcessor<Eng>,
    );
    stated
}

impl<Eng: Send + Sync + 'static> Service for EmulatedService<Eng> {
    fn definition(&self) -> &dyn smithy_server_runtime::ErasedServiceDefinition {
        // The model-derived half of this service — identity, protocol, routing
        // table, and the default error renderers — lives in the generated entry.
        // The router reads it through this one accessor. Do not edit the entry.
        &self.entry
    }

    fn can_handle(&self, parts: &http::request::Parts) -> bool {
        // Claim a request whose resolved route key is this service's signing
        // name. Edit this for anything the model does not express — a signing
        // name shared by several services, or access-key-id-based routing.
        match smithy_server_runtime::resolve_route_key(parts) {
            Some(key) => key == self.entry.identity().signing_name(),
            None => false,
        }
    }

    fn override_operation(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<&dyn ErasedOperation> {
        // NOT a re-route: the key is the one the generated table's own protocol resolves, and
        // the operation it names is the one served — wrapped in [`StatedPerOperation`] so a
        // request refused for a COLLECTION member is worded with that collection in hand.
        // Every other key, and a key the model does not name, resolves to `None` here and is
        // served by the generated table exactly as before.
        let key = self.entry.protocol().routing_key(req).ok()?;
        self.stated.get(key)
    }

    fn override_refusal(&self, refusal: &Refusal) -> Option<Refused> {
        // The centralized walk calls this on a framework-level refusal (an absent
        // required member, or a value outside a declared bound) before any handler
        // runs. This service is `awsJson1_1`, where AWS answers such a refusal as
        // `400 ValidationException` with the `N validation error(s) detected: …`
        // envelope — which is why the whole wording is [`list_element_refusals`], over the
        // shared statement of that envelope, rather than anything worded here.
        //
        // It is handed the violations ALONE, no request, so a clause about a collection member
        // has only the collection that member held determined by the walk's own summary (the
        // EMPTY one), and no operation to resolve a member name against. A wrapped operation's
        // refusal is stated before this walk is reached, with both in hand; one that gets here
        // anyway is stated by the SAME module, so the wording cannot differ between the two
        // paths. An authentication refusal keeps the framework's wording: it is not an
        // input-constraint failure.
        match refusal {
            Refusal::Invalid(violations) => {
                list_element_refusals::stated(violations, &HashMap::new(), None)
            }
            _ => None,
        }
    }

    fn override_routing_error(
        &self,
        req: &aws_smithy_runtime_api::http::Request,
    ) -> Option<aws_smithy_runtime_api::http::Response> {
        // The router calls this when a request reached this service but named no
        // modeled operation — neither `override_operation` nor the generated
        // routing table resolved it. Returning `None` renders the protocol-correct
        // default for this service's envelope (query -> 400 InvalidAction text/xml,
        // awsJson -> 404, rpcv2Cbor -> 404, rest -> 501). Return `Some(resp)` to
        // word that routing failure in your own envelope instead.
        let _ = req;
        None
    }

    fn override_framework_error(
        &self,
        error: &aws_smithy_schema_server::ProtocolError,
    ) -> Option<aws_smithy_runtime_api::http::Response> {
        // The router calls this on a transport-level failure it detects up front —
        // before (or instead of) naming an operation — such as a malformed
        // `aws-chunked` body. Returning `None` keeps the entry's protocol-correct
        // rendering. Return `Some(resp)` to reword that failure in your own
        // envelope. The error is borrowed, so the default renderer can still
        // consume it on `None`.
        let _ = error;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{floating_point_member_paths, Arc, EmulatedService};

    /// The model this crate was generated from, which ships beside it.
    const MODEL_PATH: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/smithy-model/com-amazonaws-rekognition-rekognitionservice.json"
    );

    /// RULE applied to the whole surface: every FLOATING-POINT member a constraint clause
    /// can be stated about — one reachable from an operation's input and declaring a
    /// `@range` — is covered by [`floating_point_member_paths`] AT THE PATH the validating
    /// walk reports it under, so its clause quotes the submitted value in the member's
    /// modelled type.
    ///
    /// The paths come from the MODEL rather than from a second hand-written list: a float
    /// member added to an input shape, a `@range` put on one that had none, or a nested
    /// shape bound under a member [`VALIDATED_SHAPES`] does not name, fails here instead of
    /// quietly having its clause state an integer. The comparison is on the WHOLE path, not
    /// on the member's own name, because this model names many distinct members
    /// `MinConfidence`: one covered `…minConfidence` must not stand for another's.
    #[test]
    fn every_bounded_float_member_is_covered() {
        let model = std::fs::read_to_string(MODEL_PATH)
            .expect("the model that generated this crate ships beside it");
        let model: serde_json::Value =
            serde_json::from_str(&model).expect("the model that generated this crate is JSON");
        let shapes = model["shapes"]
            .as_object()
            .expect("a Smithy model declares shapes");

        // Walk out from every operation's INPUT, since a clause names a member of a
        // request, carrying the path the walk reports that shape's members under. A
        // member's own traits or its target shape's may carry the `@range`.
        let mut pending: Vec<(&str, String)> = shapes
            .iter()
            .filter(|(_, shape)| shape["type"] == "operation")
            .filter_map(|(_, shape)| shape["input"]["target"].as_str())
            .map(|target| (target, String::new()))
            .collect();
        let mut visited: std::collections::BTreeSet<(&str, String)> =
            std::collections::BTreeSet::new();
        let mut bounded_floats: std::collections::BTreeSet<String> =
            std::collections::BTreeSet::new();
        while let Some((id, prefix)) = pending.pop() {
            if !visited.insert((id, prefix.clone())) {
                continue;
            }
            let Some(shape) = shapes.get(id) else {
                continue;
            };
            // One step deeper, under `segment`.
            let under = |segment: &str| {
                if prefix.is_empty() {
                    segment.to_string()
                } else {
                    format!("{prefix}.{segment}")
                }
            };
            match shape["type"].as_str() {
                Some("structure" | "union") => {
                    let Some(members) = shape["members"].as_object() else {
                        continue;
                    };
                    for (name, member) in members {
                        let Some(target) = member["target"].as_str() else {
                            continue;
                        };
                        // The casing of a path segment is the framework's; a member names
                        // itself in lowerCamel.
                        let mut segment = name.chars();
                        let Some(first) = segment.next() else {
                            continue;
                        };
                        let path = under(&first.to_lowercase().chain(segment).collect::<String>());
                        pending.push((target, path.clone()));
                        let Some(targeted) = shapes.get(target) else {
                            continue;
                        };
                        let is_float =
                            matches!(targeted["type"].as_str(), Some("float" | "double"));
                        let bounded = !member["traits"]["smithy.api#range"].is_null()
                            || !targeted["traits"]["smithy.api#range"].is_null();
                        if is_float && bounded {
                            bounded_floats.insert(path);
                        }
                    }
                }
                // A collection step names the element's 1-based POSITION, which belongs to
                // one request rather than to the model, so it is carried as `*`: no bounded
                // float sits under a collection in this model, and one added there arrives
                // here as a path no catalog entry can match, which is the right failure.
                Some("list" | "set") => {
                    if let Some(target) = shape["member"]["target"].as_str() {
                        pending.push((target, under("*.member")));
                    }
                }
                Some("map") => {
                    for slot in ["key", "value"] {
                        if let Some(target) = shape[slot]["target"].as_str() {
                            pending.push((target, under("*.member")));
                        }
                    }
                }
                _ => {}
            }
        }

        assert!(
            !bounded_floats.is_empty(),
            "case the model's surface: this service's inputs declare float members under a \
             @range, so finding none means this walk reads the model wrongly"
        );
        let covered = floating_point_member_paths();
        for path in &bounded_floats {
            assert!(
                covered.contains(path),
                "case {path:?}: the model declares this float member under a @range at this \
                 path, so a clause about it must quote its value as a float; no path in \
                 {covered:?} is it"
            );
        }
    }

    /// An engine type for a service built only to be asked which operations it states from
    /// the request: the wrapper holds the operations, and an operation reaches its store only
    /// while serving a request, which this test never sends.
    #[derive(Debug)]
    struct NoRequestServed;

    /// Every operation whose input declares a LIST of scalar elements that a clause of this
    /// service can be stated about — one whose element shape carries a constraint, or one the
    /// model bounds by `@length` — is served through [`StatedPerOperation`], so a constraint
    /// one of its elements breaks is stated at the list member and a clause about the list
    /// itself quotes the list the request sent.
    ///
    /// The set comes from the MODEL rather than from a second hand-written list: an operation
    /// this model grows such a member in, a constraint put on an element shape that had none,
    /// or a `@length` put on a list that had none, fails here instead of quietly keeping the
    /// framework's own clause. The walk reaches a list nested inside a structure too, since a
    /// clause names such a member the same way. A list of STRUCTURES is not one of them: this
    /// layer renders no structure, so there is nothing for such a clause to quote.
    #[test]
    fn every_operation_declaring_a_constrained_list_is_stated() {
        let model = std::fs::read_to_string(MODEL_PATH)
            .expect("the model that generated this crate ships beside it");
        let model: serde_json::Value =
            serde_json::from_str(&model).expect("the model that generated this crate is JSON");
        let shapes = model["shapes"]
            .as_object()
            .expect("a Smithy model declares shapes");

        // Whether `member` — a list's member, as the model writes it — carries a constraint of
        // its own or targets a shape that does: the classes an element clause can nest
        // (`@length`, `@pattern`, an enumerated value set).
        let constrained = |member: &serde_json::Value| {
            let traits = |shape: &serde_json::Value| {
                ["smithy.api#length", "smithy.api#pattern", "smithy.api#enum"]
                    .iter()
                    .any(|name| !shape["traits"][name].is_null())
            };
            if traits(member) {
                return true;
            }
            member["target"]
                .as_str()
                .and_then(|target| shapes.get(target))
                .is_some_and(|targeted| traits(targeted) || targeted["type"] == "enum")
        };
        // Whether a list's elements are SCALARS, which is what this layer can render: a list
        // of structures, of blobs or of collections has no rendering, so no clause about it
        // can quote it.
        let scalar_elements = |list: &serde_json::Value| {
            list["member"]["target"]
                .as_str()
                .and_then(|target| shapes.get(target))
                .is_some_and(|element| {
                    !matches!(
                        element["type"].as_str(),
                        Some("structure" | "union" | "list" | "set" | "map" | "blob" | "document")
                    )
                })
        };

        let mut stating: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        let mut declared: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
        for (id, operation) in shapes
            .iter()
            .filter(|(_, shape)| shape["type"] == "operation")
        {
            let name = id.rsplit('#').next().unwrap_or(id);
            declared.insert(name);
            let Some(input) = operation["input"]["target"].as_str() else {
                continue;
            };
            // Out from this operation's input over the structures it nests, since a list
            // member inside one earns the same clause as a top-level one.
            let mut pending = vec![input];
            let mut visited: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();
            while let Some(shape_id) = pending.pop() {
                if !visited.insert(shape_id) {
                    continue;
                }
                let Some(shape) = shapes.get(shape_id) else {
                    continue;
                };
                let Some(members) = shape["members"].as_object() else {
                    continue;
                };
                for member in members.values() {
                    let Some(target) = member["target"].as_str() else {
                        continue;
                    };
                    let Some(targeted) = shapes.get(target) else {
                        continue;
                    };
                    match targeted["type"].as_str() {
                        Some("structure" | "union") => pending.push(target),
                        Some("list" | "set") => {
                            // A clause can be stated about this list when the model constrains
                            // its elements or bounds the list itself — and only when those
                            // elements render, which is what a clause quotes.
                            let bounded = !targeted["traits"]["smithy.api#length"].is_null()
                                || !member["traits"]["smithy.api#length"].is_null();
                            if scalar_elements(targeted)
                                && (bounded || constrained(&targeted["member"]))
                            {
                                stating.insert(name);
                            } else if let Some(element) = targeted["member"]["target"].as_str() {
                                // A list of STRUCTURES: its elements' own members are reached
                                // under their own names, so the structure is walked too.
                                pending.push(element);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        assert!(
            !stating.is_empty(),
            "case the model's surface: this service's inputs declare lists a clause can be \
             stated about, so finding none means this walk reads the model wrongly"
        );
        let service = EmulatedService::new(Arc::new(NoRequestServed));
        // BOTH directions, over every operation the model declares: one whose input can earn
        // such a clause is served through the pass, and one that cannot is NOT — a request to
        // it would otherwise be read a second time for a clause it can never produce.
        let diverging: Vec<(&str, bool)> = declared
            .iter()
            .copied()
            .map(|name| (name, service.stated.get(name).is_some()))
            .filter(|(name, registered)| *registered != stating.contains(name))
            .collect();
        assert!(
            diverging.is_empty(),
            "case {diverging:?}: an operation whose input declares a list a clause can be \
             stated about is served through the pass that states one, and one whose input \
             declares none is not; each pair here is an operation and whether it is registered"
        );
    }
}
