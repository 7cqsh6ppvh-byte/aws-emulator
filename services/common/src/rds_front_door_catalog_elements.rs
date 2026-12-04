// SPDX-License-Identifier: CC0-1.0

//! The capability elements the shared `rds` Query front door publishes on a record of its
//! engine-version and orderable-option catalogs that no view's model declares.
//!
//! # The gap this closes
//!
//! Amazon RDS, Amazon DocumentDB and Amazon Neptune are views of ONE Query front door, and
//! that door answers `DescribeDBEngineVersions` and `DescribeOrderableDBInstanceOptions`
//! from its own internal record shape rather than from the published model of the view a
//! client addressed: the recorded wire of a document-engine catalog read carries
//! `MinorEngineVersion`, `SupportsRDSProxy` and `SupportsCluster` on an engine-version
//! record, `MajorEngineVersion`, `MinorEngineVersion` and `SupportsSnapshotUpgrade` on each
//! of its upgrade targets, and `SupportsOptimizedReads`, `SupportsOptimizedWrites` and
//! `RequiresCustomProcessorFeatures` on an orderable option — elements
//! `smithy_query(query="shape",shape="DBEngineVersion,UpgradeTarget,OrderableDBInstanceOption")`
//! finds in NONE of the three models. A client that branches on one of them reads absence
//! where the door answers an explicit value, and cannot tell "this engine does not offer
//! it" from "the service did not answer".
//!
//! Every one of those elements is an engine-fixed fact the engine's own published catalog
//! already holds ([`crate::docdb_engine_catalog`]) — the capability sets that catalog
//! publishes are what the projections of both views report the modelled half of — so the
//! values are READ from that one catalog here rather than restated.
//!
//! A member no model declares has no generated field to carry it, and the models in
//! `smithy-model/` are the vendored contract, so this closes the gap at the typed
//! [`Operation`] seam instead — exactly as [`crate::query_decimal_floats`] closes the
//! floating-point rendering gap, and in the same shape: the wrapped operation's output is
//! serialized with each catalog record carrying the elements above, and nothing else about
//! the walk changes. Every modelled element keeps its name, its order and its schema, and a
//! record of an engine whose control plane publishes no such catalog is untouched.
//!
//! # How a service serves its operations through it
//!
//! From its routing table, where its operations are constructed, as with any other wrapper
//! of this crate:
//!
//! ```ignore
//! table.serve_behind(
//!     crate::ops::describe_db_engine_versions::DescribeDBEngineVersions::new(engine),
//!     CallKind::Reporting,
//!     CatalogElementsOperation::new,
//! );
//! ```
//!
//! The wrapper runs the framework's own deserialize -> validate -> handle -> serialize
//! sequence ([`smithy_server_runtime::run_operation_http`]) and forwards the wrapped
//! operation's modelled auth schemes, so no status, code or message is this module's. A
//! service that reaches its output as a `&dyn SerializableStruct` instead wraps it with
//! [`CatalogElementsRef`].

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_schema::serde::{SerdeError, SerializableStruct, ShapeSerializer};
use aws_smithy_schema::{Schema, ShapeId, ShapeType};
use aws_smithy_types::{BigDecimal, BigInteger, DateTime, Document};
use smithy_server_runtime::{
    BoxFuture, ErasedOperation, Operation, OperationContext, PreDispatchProtocol, Service,
};

/// The namespace the synthetic member schemas below carry: the front door's own, since the
/// elements are the DOOR's internal projection rather than any one view's model. The XML
/// writer names an element from the member's own name (`xml_element_name` reads
/// `@xmlName`, then the member name), so the namespace is the element's identity and never
/// reaches the wire.
const FRONT_DOOR_NAMESPACE: &str = "com.amazonaws.rds";

/// One element this module writes: a member schema and the value it carries.
enum PublishedElement {
    /// A boolean capability flag.
    Flag(&'static Schema, bool),
    /// A string-valued element (a version component).
    Text(&'static Schema, String),
}

impl PublishedElement {
    /// Write this element through the codec's own serializer, as the member it is.
    fn write(&self, serializer: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        match self {
            Self::Flag(schema, value) => serializer.write_boolean(schema, *value),
            Self::Text(schema, value) => serializer.write_string(schema, value),
        }
    }
}

/// One synthetic member schema: an element of `record` named `member`, of `shape_type`.
///
/// `index` is the member's position among the ones THIS module writes; nothing on the
/// serialize side reads it (the XML writer reads the element name alone), and no
/// deserializer ever sees one of these, because no request carries a response record.
macro_rules! element_schema {
    ($name:ident, $record:literal, $member:literal, $shape_type:expr, $index:literal) => {
        static $name: Schema = Schema::new_member(
            ShapeId::from_static(
                concat!("com.amazonaws.rds#", $record, "$", $member),
                FRONT_DOOR_NAMESPACE,
                $member,
            ),
            $shape_type,
            $member,
            $index,
        );
    };
}

// The engine-version record's own elements.
element_schema!(
    VERSION_MINOR,
    "DBEngineVersion",
    "MinorEngineVersion",
    ShapeType::String,
    0
);
element_schema!(
    VERSION_RDS_PROXY,
    "DBEngineVersion",
    "SupportsRDSProxy",
    ShapeType::Boolean,
    1
);
element_schema!(
    VERSION_CLUSTER,
    "DBEngineVersion",
    "SupportsCluster",
    ShapeType::Boolean,
    2
);

// One upgrade target of such a record.
element_schema!(
    TARGET_MAJOR,
    "UpgradeTarget",
    "MajorEngineVersion",
    ShapeType::String,
    0
);
element_schema!(
    TARGET_MINOR,
    "UpgradeTarget",
    "MinorEngineVersion",
    ShapeType::String,
    1
);
element_schema!(
    TARGET_SNAPSHOT_UPGRADE,
    "UpgradeTarget",
    "SupportsSnapshotUpgrade",
    ShapeType::Boolean,
    2
);

// One orderable instance option.
element_schema!(
    OPTION_OPTIMIZED_READS,
    "OrderableDBInstanceOption",
    "SupportsOptimizedReads",
    ShapeType::Boolean,
    0
);
element_schema!(
    OPTION_OPTIMIZED_WRITES,
    "OrderableDBInstanceOption",
    "SupportsOptimizedWrites",
    ShapeType::Boolean,
    1
);
element_schema!(
    OPTION_CUSTOM_PROCESSOR_FEATURES,
    "OrderableDBInstanceOption",
    "RequiresCustomProcessorFeatures",
    ShapeType::Boolean,
    2
);

/// A record of one of this door's published catalogs, as the shapes of every view name it.
///
/// Matched by SHAPE NAME: the three models of this one door declare these records under the
/// same names in their own namespaces, so one rule serves whichever view answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CatalogRecord {
    /// `DBEngineVersion` — one published engine version.
    EngineVersion,
    /// `UpgradeTarget` — one version an engine version can be upgraded to.
    UpgradeTarget,
    /// `OrderableDBInstanceOption` — one orderable (version, class, storage type).
    OrderableOption,
}

impl CatalogRecord {
    /// The record `schema` names, or `None` for every other structure.
    fn of(schema: &Schema) -> Option<Self> {
        match schema.shape_id().shape_name() {
            "DBEngineVersion" => Some(Self::EngineVersion),
            "UpgradeTarget" => Some(Self::UpgradeTarget),
            "OrderableDBInstanceOption" => Some(Self::OrderableOption),
            _ => None,
        }
    }

    /// The elements this door publishes on this record, for the engine and version the
    /// record itself reports ([`RecordIdentity`]).
    ///
    /// EMPTY unless the record is of an engine whose own control plane publishes the
    /// capability catalog these elements are read from ([`published_catalog`]): a record of
    /// an engine this door answers from its own tables carries what that door's model
    /// declares and nothing this module invents for it.
    ///
    /// A record that names a RELEASE the catalog publishes no row for gets none of them
    /// either, rather than the capability flags without the release components: the
    /// elements of one record are published together or not at all, so a client reading the
    /// record cannot find half a projection. Every record this door serves for such an
    /// engine comes from that catalog, so the empty answer is the unreachable case stated
    /// rather than a silent partial one.
    fn published_elements(self, identity: &RecordIdentity) -> Vec<PublishedElement> {
        let Some(catalog) = published_catalog(identity.engine.as_deref().unwrap_or_default())
        else {
            return Vec::new();
        };
        let version = identity.engine_version.as_deref().unwrap_or_default();
        match self {
            Self::EngineVersion => {
                let Some(release) = (catalog.release)(version) else {
                    return Vec::new();
                };
                vec![
                    PublishedElement::Text(&VERSION_MINOR, release.minor.to_string()),
                    PublishedElement::Flag(&VERSION_RDS_PROXY, catalog.versions.rds_proxy),
                    PublishedElement::Flag(&VERSION_CLUSTER, catalog.versions.cluster),
                ]
            }
            Self::UpgradeTarget => {
                let Some(release) = (catalog.release)(version) else {
                    return Vec::new();
                };
                vec![
                    PublishedElement::Text(&TARGET_MAJOR, release.major.to_string()),
                    PublishedElement::Text(&TARGET_MINOR, release.minor.to_string()),
                    PublishedElement::Flag(
                        &TARGET_SNAPSHOT_UPGRADE,
                        catalog.versions.snapshot_upgrade,
                    ),
                ]
            }
            Self::OrderableOption => vec![
                PublishedElement::Flag(
                    &OPTION_OPTIMIZED_READS,
                    catalog.options.optimized_reads,
                ),
                PublishedElement::Flag(
                    &OPTION_OPTIMIZED_WRITES,
                    catalog.options.optimized_writes,
                ),
                PublishedElement::Flag(
                    &OPTION_CUSTOM_PROCESSOR_FEATURES,
                    catalog.options.requires_custom_processor_features,
                ),
            ],
        }
    }
}

/// The capability catalog ONE engine's own control plane publishes, as the elements above
/// are read from it.
///
/// It is the three answers a record needs: what every VERSION of that engine can do, what
/// every orderable OPTION of it offers, and the published row of one of its releases, which
/// carries that release's own version components.
struct PublishedCatalog {
    /// The capabilities every published version of the engine reports.
    versions: crate::docdb_engine_catalog::VersionCapabilities,
    /// The capabilities every orderable option of it reports.
    options: crate::docdb_engine_catalog::OptionCapabilities,
    /// The engine's published row for one release, or `None` for a release it does not
    /// publish.
    release: fn(&str) -> Option<&'static crate::docdb_engine_catalog::EngineVersion>,
}

/// The catalog `engine`'s own control plane publishes, or `None` for an engine this front
/// door answers from its OWN tables.
///
/// A LOOKUP by engine name rather than a comparison against one: the rule is about an
/// engine whose control plane publishes such a catalog, so another of this door's sibling
/// control planes is served by giving it a row here — which is what the open report on the
/// same elements for this door's own engines needs — rather than by widening a branch.
fn published_catalog(engine: &str) -> Option<PublishedCatalog> {
    if engine.eq_ignore_ascii_case(crate::docdb_engine_catalog::ENGINE) {
        return Some(PublishedCatalog {
            versions: crate::docdb_engine_catalog::VERSION_CAPABILITIES,
            options: crate::docdb_engine_catalog::OPTION_CAPABILITIES,
            release: crate::docdb_engine_catalog::engine_version,
        });
    }
    None
}

/// What a record says about ITSELF, read off the members it writes: which engine it is a
/// record of, and which release of it.
///
/// Both are modelled members of all three records (`Engine`, `EngineVersion`), so the
/// elements this module adds are answered from the record's own content rather than from
/// the request that asked for it — one report carries records of several engines, and a
/// record is projected the same way whichever call reports it.
#[derive(Debug, Default)]
struct RecordIdentity {
    /// `Engine`.
    engine: Option<String>,
    /// `EngineVersion`.
    engine_version: Option<String>,
}

impl RecordIdentity {
    /// Note `value` when `schema` is one of the two members this identity is read from.
    fn note(&mut self, schema: &Schema, value: &str) {
        match schema.member_name() {
            Some("Engine") => self.engine = Some(value.to_string()),
            Some("EngineVersion") => self.engine_version = Some(value.to_string()),
            _ => {}
        }
    }
}

/// One output shape, serialized with every catalog record carrying the elements this door
/// publishes on it.
///
/// Built by [`CatalogElementsOperation`]; there is no reason to name this type elsewhere.
pub struct CatalogElements<T>(pub T);

impl<T: SerializableStruct> SerializableStruct for CatalogElements<T> {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        self.0.serialize_members(&mut CatalogSerializer {
            inner: s,
            noting: None,
        })
    }
}

/// One BORROWED structure serialized with the same rule.
///
/// A structure NESTED under a wrapped output is re-wrapped so the rule reaches every depth:
/// a catalog record is never the output's own shape (it sits inside a list of them, and an
/// upgrade target inside a list inside one of those), and the codec walks a nested
/// structure with its OWN serializer, so the wrapper re-enters at each level. A service
/// that renders its whole protocol envelope itself reaches its output here too.
pub struct CatalogElementsRef<'a>(pub &'a dyn SerializableStruct);

impl SerializableStruct for CatalogElementsRef<'_> {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        self.0.serialize_members(&mut CatalogSerializer {
            inner: s,
            noting: None,
        })
    }
}

/// One catalog record, serialized as the front door publishes it: its own modelled members
/// first, then the elements of [`CatalogRecord::published_elements`].
///
/// The record's `Engine` and `EngineVersion` are read as the record writes them, so the
/// added elements are a function of the record itself.
struct PublishedCatalogRecord<'a> {
    /// Which catalog record this is.
    record: CatalogRecord,
    /// The record as the handler built it.
    inner: &'a dyn SerializableStruct,
}

impl SerializableStruct for PublishedCatalogRecord<'_> {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        let mut identity = RecordIdentity::default();
        {
            let mut noting = CatalogSerializer {
                inner: &mut *s,
                noting: Some(&mut identity),
            };
            self.inner.serialize_members(&mut noting)?;
        }
        for element in self.record.published_elements(&identity) {
            element.write(s)?;
        }
        Ok(())
    }
}

/// The serializer a wrapped output is walked with: every call is forwarded to the codec's
/// own serializer unchanged, except a STRUCTURE, which is re-entered — as a published
/// catalog record when its shape is one, and as a plain pass-through otherwise.
struct CatalogSerializer<'a, 'n> {
    inner: &'a mut dyn ShapeSerializer,
    /// Where the members written at THIS level are noted, while the level is a catalog
    /// record's own; `None` everywhere else, so a nested list or structure notes nothing.
    noting: Option<&'n mut RecordIdentity>,
}

impl ShapeSerializer for CatalogSerializer<'_, '_> {
    fn write_struct(
        &mut self,
        schema: &Schema,
        value: &dyn SerializableStruct,
    ) -> Result<(), SerdeError> {
        match CatalogRecord::of(schema) {
            Some(record) => self
                .inner
                .write_struct(schema, &PublishedCatalogRecord { record, inner: value }),
            None => self.inner.write_struct(schema, &CatalogElementsRef(value)),
        }
    }

    fn write_list(
        &mut self,
        schema: &Schema,
        write_elements: &dyn Fn(&mut dyn ShapeSerializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        self.inner.write_list(schema, &|inner| {
            write_elements(&mut CatalogSerializer {
                inner,
                noting: None,
            })
        })
    }

    fn write_map(
        &mut self,
        schema: &Schema,
        write_entries: &dyn Fn(&mut dyn ShapeSerializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        self.inner.write_map(schema, &|inner| {
            write_entries(&mut CatalogSerializer {
                inner,
                noting: None,
            })
        })
    }

    fn write_boolean(&mut self, schema: &Schema, value: bool) -> Result<(), SerdeError> {
        self.inner.write_boolean(schema, value)
    }

    fn write_byte(&mut self, schema: &Schema, value: i8) -> Result<(), SerdeError> {
        self.inner.write_byte(schema, value)
    }

    fn write_short(&mut self, schema: &Schema, value: i16) -> Result<(), SerdeError> {
        self.inner.write_short(schema, value)
    }

    fn write_integer(&mut self, schema: &Schema, value: i32) -> Result<(), SerdeError> {
        self.inner.write_integer(schema, value)
    }

    fn write_long(&mut self, schema: &Schema, value: i64) -> Result<(), SerdeError> {
        self.inner.write_long(schema, value)
    }

    fn write_float(&mut self, schema: &Schema, value: f32) -> Result<(), SerdeError> {
        self.inner.write_float(schema, value)
    }

    fn write_double(&mut self, schema: &Schema, value: f64) -> Result<(), SerdeError> {
        self.inner.write_double(schema, value)
    }

    fn write_big_integer(&mut self, schema: &Schema, value: &BigInteger) -> Result<(), SerdeError> {
        self.inner.write_big_integer(schema, value)
    }

    fn write_big_decimal(&mut self, schema: &Schema, value: &BigDecimal) -> Result<(), SerdeError> {
        self.inner.write_big_decimal(schema, value)
    }

    /// The one read this serializer takes beside forwarding: a record's own `Engine` and
    /// `EngineVersion`, which decide the elements written after its members.
    fn write_string(&mut self, schema: &Schema, value: &str) -> Result<(), SerdeError> {
        if let Some(identity) = self.noting.as_deref_mut() {
            identity.note(schema, value);
        }
        self.inner.write_string(schema, value)
    }

    fn write_blob(&mut self, schema: &Schema, value: &[u8]) -> Result<(), SerdeError> {
        self.inner.write_blob(schema, value)
    }

    fn write_timestamp(&mut self, schema: &Schema, value: &DateTime) -> Result<(), SerdeError> {
        self.inner.write_timestamp(schema, value)
    }

    fn write_document(&mut self, schema: &Schema, value: &Document) -> Result<(), SerdeError> {
        self.inner.write_document(schema, value)
    }

    fn write_null(&mut self, schema: &Schema) -> Result<(), SerdeError> {
        self.inner.write_null(schema)
    }
}

/// One modelled operation served with every catalog record of its response carrying the
/// elements this front door publishes on it.
pub struct CatalogElementsOperation<O> {
    /// The operation that serves the call.
    operation: O,
    /// The protocol envelope the framework renders a pre-dispatch failure of this operation
    /// in — the same value the generated shim passes.
    pre_dispatch: PreDispatchProtocol<'static>,
}

impl<O> CatalogElementsOperation<O> {
    /// Wrap one operation, already constructed from the shared engine, whose pre-dispatch
    /// failures render in `pre_dispatch`.
    pub fn new(operation: O, pre_dispatch: PreDispatchProtocol<'static>) -> Self {
        Self {
            operation,
            pre_dispatch,
        }
    }
}

impl<O: Operation> Operation for CatalogElementsOperation<O> {
    type Input = O::Input;
    type Output = CatalogElements<O::Output>;
    type Error = O::Error;

    const NAME: &'static str = O::NAME;
    const INPUT_SCHEMA: &'static Schema = O::INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static Schema = O::OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = O::SUCCESS_STATUS;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        // The handler's own answer, untouched: only how it is RENDERED changes.
        self.operation.handle(input, ctx).await.map(CatalogElements)
    }
}

impl<O> ErasedOperation for CatalogElementsOperation<O>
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
            // The framework's own per-request sequence, driven with THIS wrapper as the
            // operation: the handler it calls is the wrapped one, so the only difference is
            // the serializer the output is written with.
            smithy_server_runtime::run_operation_http(self, svc, req, ctx, self.pre_dispatch).await
        })
    }

    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // The wrapped operation's modelled schemes: wrapping must not change which
        // credentials sign a call.
        self.operation.auth_schemes()
    }
}
