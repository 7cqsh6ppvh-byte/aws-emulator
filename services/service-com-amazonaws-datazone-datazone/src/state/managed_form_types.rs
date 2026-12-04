// SPDX-License-Identifier: CC0-1.0

//! The metadata form types the SERVICE defines, and the records every domain is born
//! holding for them.
//!
//! `FormTypeName`'s own pattern admits one optional namespace prefix,
//! `^(amazon.datazone.)?…` (smithy_query shape="FormTypeName"), and that namespace is the
//! service's own: the form types in it are defined by Amazon DataZone rather than by a
//! caller, so a domain carries them from the moment it is created and `GetFormType`
//! resolves one without any `CreateFormType` ever being called for it. The same ownership
//! is why a caller can neither create nor delete a name this module lists
//! ([`service_defined_form_type_message`]).
//!
//! Each entry's model is the type's own Smithy structure, carrying the member annotations
//! DataZone documents for it — `@amazon.datazone#searchable` for a member that is indexed
//! for search and `@amazon.datazone#timeSeriesSummary` for the members of a time series
//! form that are summarised, which is how a client discovers which members those are.
//!
//! SOURCE: the service model declares no shape for any of these types — it models the
//! form-type API, not the catalog of types the service ships — so the names and the
//! members below are the ones the Amazon DataZone user guide documents for them (the data
//! quality form type, whose summarised members this emulator serves, is documented at
//! <https://docs.aws.amazon.com/datazone/latest/userguide/datazone-data-quality.html>).
//! Every domain holds exactly these, so nothing here is keyed to one request.

use std::collections::BTreeMap;

use super::{FormType, FormTypeRevision, FIRST_REVISION_NUMBER, FORM_TYPE_STATUS_ENABLED};

/// The namespace of the metadata form types the SERVICE defines, which `FormTypeName`'s
/// own pattern admits as an optional prefix (`^(amazon.datazone.)?…`, smithy_query
/// shape="FormTypeName").
///
/// Every type this module lists is in it, and a type in it is registered in every domain:
/// so a form naming one is admitted whether or not a caller ever created a form type.
pub const SERVICE_FORM_TYPE_NAMESPACE: &str = "amazon.datazone.";

/// One metadata form type the service defines: the name it is addressed by and the Smithy
/// model a read of it reports.
#[derive(Debug, Clone, Copy)]
pub struct ManagedFormType {
    /// The qualified `FormTypeName`, in [`SERVICE_FORM_TYPE_NAMESPACE`].
    pub name: &'static str,
    /// The `smithy` member of the modelled `Model` union — the only member it has
    /// (smithy_query shape="Model") — for this type.
    pub model_smithy: &'static str,
}

/// Every form type the service defines, in name order.
///
/// See this module's own documentation for where the catalog comes from. A type is listed
/// here exactly when the service owns it, so this one list decides all three of what a
/// new domain holds, what a read resolves, and what a create or a delete is refused on.
pub const MANAGED_FORM_TYPES: &[ManagedFormType] = &[
    ManagedFormType {
        name: "amazon.datazone.AssetCommonDetailsFormType",
        model_smithy: "\
structure AssetCommonDetailsFormType {
    @amazon.datazone#searchable
    readMe: String
}",
    },
    ManagedFormType {
        // The data quality form type: a time series form, whose two SUMMARISED members
        // are the ones annotated @amazon.datazone#timeSeriesSummary.
        name: "amazon.datazone.DataQualityResultFormType",
        model_smithy: "\
structure DataQualityResultFormType {
    @amazon.datazone#timeSeriesSummary
    passingPercentage: Double

    @amazon.datazone#timeSeriesSummary
    evaluationsCount: Integer

    evaluations: EvaluationResults
}",
    },
    ManagedFormType {
        name: "amazon.datazone.GlueTableFormType",
        model_smithy: "\
structure GlueTableFormType {
    catalogId: String

    @amazon.datazone#searchable
    tableName: String

    @amazon.datazone#searchable
    tableDescription: String

    sourceLocation: String

    region: String
}",
    },
    ManagedFormType {
        name: "amazon.datazone.RedshiftTableFormType",
        model_smithy: "\
structure RedshiftTableFormType {
    databaseName: String

    schemaName: String

    @amazon.datazone#searchable
    tableName: String

    @amazon.datazone#searchable
    tableDescription: String

    region: String
}",
    },
    ManagedFormType {
        name: "amazon.datazone.RelationalTableFormType",
        model_smithy: "\
structure RelationalTableFormType {
    @amazon.datazone#searchable
    tableName: String

    @amazon.datazone#searchable
    tableDescription: String

    columns: ColumnList
}",
    },
    ManagedFormType {
        name: "amazon.datazone.S3ObjectCollectionFormType",
        model_smithy: "\
structure S3ObjectCollectionFormType {
    bucketArn: String

    objectCount: Integer

    region: String
}",
    },
];

/// The form type the service defines under `name`, when it defines one.
///
/// The one predicate every handler that has to tell a service-defined form type from a
/// caller's own reads, so a read, a create and a delete cannot disagree about which names
/// the service owns. The comparison is exact: a form type is addressed by its name, and a
/// name in the service's namespace that this catalog does not list is not a type the
/// service defines.
#[must_use]
pub fn managed_form_type(name: &str) -> Option<&'static ManagedFormType> {
    MANAGED_FORM_TYPES
        .iter()
        .find(|managed| managed.name == name)
}

/// The form types a NEW domain is created holding: one stored record per form type the
/// service defines, keyed the way every form type of a domain is (by its name).
///
/// Each is at its first revision, `ENABLED` (the usable member of `FormTypeStatus`), and
/// created at the instant the domain was — the service registered it as part of creating
/// the domain. None of them was created BY anyone or IN any project, so each carries no
/// `createdBy` and no owning project, and a read reports those members absent rather than
/// attributing a service-owned type to the caller.
#[must_use]
pub fn managed_form_types(domain_id: &str, created_at_ms: i64) -> BTreeMap<String, FormType> {
    MANAGED_FORM_TYPES
        .iter()
        .map(|managed| {
            (
                managed.name.to_string(),
                FormType {
                    name: managed.name.to_string(),
                    domain_id: domain_id.to_string(),
                    owning_project_id: None,
                    revisions: BTreeMap::from([(
                        FIRST_REVISION_NUMBER,
                        FormTypeRevision {
                            revision: FIRST_REVISION_NUMBER,
                            model_smithy: managed.model_smithy.to_string(),
                            status: FORM_TYPE_STATUS_ENABLED.to_string(),
                            description: None,
                            created_at_ms,
                            created_by: None,
                        },
                    )]),
                },
            )
        })
        .collect()
}

/// The `ConflictException` message a create or a delete addressing a form type the service
/// defines is refused with.
///
/// The namespace is service-owned, so neither call is something a caller may do: the type
/// is already registered in every domain, and nothing a caller does registers or
/// unregisters it. The sentence names the form type the request asked for, which is what
/// says which name was refused.
#[must_use]
pub fn service_defined_form_type_message(name: &str) -> String {
    format!(
        "The form type {name} is defined by Amazon DataZone, so it cannot be created or deleted."
    )
}
