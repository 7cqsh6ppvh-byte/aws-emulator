// SPDX-License-Identifier: CC0-1.0

//! The package records this surface ANSWERS with — `PackageDetails` and
//! `DomainPackageDetails` — and the answers that carry them.
//!
//! WHY THIS MODULE EXISTS. Both records carry a member whose own documentation
//! defines its UNSET state as a null rather than as an absence: `ErrorDetails` is
//! "Additional information if the package is in an error state. Null otherwise"
//! (`smithy_query(query="doc",shape="PackageDetails",member="ErrorDetails")`, and the
//! same sentence on `DomainPackageDetails`). A client decides whether a package or an
//! association is in an error state by reading that member, so it is written on every
//! answer — as the error's details where there are some, and as an explicit null where
//! there are none. `#[smithy_macros::smithy(shape = ...)]` writes an optional member
//! only where it holds a value, so "present and null" cannot be expressed through the
//! derive, and the records below carry their own serializer instead.
//!
//! Nothing else about these answers is restated here. Each answer WRAPS the generated
//! output shape, and every member is written against the member schema the generated
//! `*_SCHEMA` static already carries, looked up by the member name the model gives it
//! — so no wire name, no shape id and no member order lives in this file a second time,
//! and a model refresh keeps being the one place they come from.
//!
//! WHERE THIS MODULE IS DECLARED: `src/service.rs`, reached as
//! [`crate::service::types_local`]. `src/ops/types/mod.rs` carries `@generated`, so a
//! model refresh rewrites it from the model and lists only the modules the generator
//! rendered, which would drop a hand-authored module's `mod` line and stop the crate
//! building.

use ::aws_smithy_schema::serde::{SerdeError, SerializableStruct, ShapeSerializer};
use ::aws_smithy_schema::Schema;

use crate::ops::types::*;

/// `PackageDetails$ErrorDetails` and `DomainPackageDetails$ErrorDetails` — the one
/// member of either record whose documentation defines its unset state as a null, and
/// so the one written whatever the record holds.
const ERROR_DETAILS: &str = "ErrorDetails";

/// The member named `name` of `shape`, read off the generated schema so this module
/// holds no second copy of a wire name.
///
/// `shape_name` names the shape in the failure, which is reachable only if a model
/// refresh dropped a member this surface answers through.
fn member(
    shape: &'static Schema,
    shape_name: &str,
    name: &str,
) -> Result<&'static Schema, SerdeError> {
    shape
        .members()
        .iter()
        .copied()
        .find(|member| member.member_name() == Some(name))
        .ok_or_else(|| SerdeError::custom(format!("{shape_name} declares no member '{name}'")))
}

/// Write `member` where the record holds a value for it, as the derive does for an
/// optional member.
fn write_text(
    s: &mut dyn ShapeSerializer,
    member: &Schema,
    held: &Option<String>,
) -> Result<(), SerdeError> {
    if let Some(value) = held {
        s.write_string(member, value.as_str())?;
    }
    Ok(())
}

/// The same for a timestamp member.
fn write_instant(
    s: &mut dyn ShapeSerializer,
    member: &Schema,
    held: &Option<::aws_smithy_types::DateTime>,
) -> Result<(), SerdeError> {
    if let Some(value) = held {
        s.write_timestamp(member, value)?;
    }
    Ok(())
}

/// Write `member` WHATEVER the record holds: the error's details, or an explicit null
/// where the record is in no error state — the half of these shapes a derived member
/// cannot express, since a derived member is written only when it has a value.
fn write_error_details(
    s: &mut dyn ShapeSerializer,
    member: &Schema,
    held: &Option<ErrorDetails>,
) -> Result<(), SerdeError> {
    match held {
        Some(details) => s.write_struct(member, details),
        None => s.write_null(member),
    }
}

/// One package as this surface reports it, with the fixed member set above.
pub struct PackageDetailsRecord<'a>(pub &'a PackageDetails);

impl SerializableStruct for PackageDetailsRecord<'_> {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        let record = self.0;
        let m = |name: &str| member(PACKAGE_DETAILS_SCHEMA, "PackageDetails", name);
        // The model's own member order, so this answer is the derived one plus the
        // member the derive cannot write.
        write_text(s, m("PackageID")?, &record.package_id)?;
        write_text(s, m("PackageName")?, &record.package_name)?;
        write_text(s, m("PackageType")?, &record.package_type)?;
        write_text(s, m("PackageDescription")?, &record.package_description)?;
        write_text(s, m("PackageStatus")?, &record.package_status)?;
        write_instant(s, m("CreatedAt")?, &record.created_at)?;
        write_instant(s, m("LastUpdatedAt")?, &record.last_updated_at)?;
        write_text(
            s,
            m("AvailablePackageVersion")?,
            &record.available_package_version,
        )?;
        write_error_details(s, m(ERROR_DETAILS)?, &record.error_details)
    }
}

/// One package/domain association as this surface reports it, on the same terms.
pub struct DomainPackageDetailsRecord<'a>(pub &'a DomainPackageDetails);

impl SerializableStruct for DomainPackageDetailsRecord<'_> {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        let record = self.0;
        let m = |name: &str| member(DOMAIN_PACKAGE_DETAILS_SCHEMA, "DomainPackageDetails", name);
        write_text(s, m("PackageID")?, &record.package_id)?;
        write_text(s, m("PackageName")?, &record.package_name)?;
        write_text(s, m("PackageType")?, &record.package_type)?;
        write_instant(s, m("LastUpdated")?, &record.last_updated)?;
        write_text(s, m("DomainName")?, &record.domain_name)?;
        write_text(s, m("DomainPackageStatus")?, &record.domain_package_status)?;
        write_text(s, m("PackageVersion")?, &record.package_version)?;
        write_text(s, m("ReferencePath")?, &record.reference_path)?;
        write_error_details(s, m(ERROR_DETAILS)?, &record.error_details)
    }
}

/// Write the one package record an answer carries, where it carries one.
fn write_package_details(
    s: &mut dyn ShapeSerializer,
    member: &Schema,
    held: &Option<PackageDetails>,
) -> Result<(), SerdeError> {
    if let Some(record) = held {
        s.write_struct(member, &PackageDetailsRecord(record))?;
    }
    Ok(())
}

/// Write one page of package records.
fn write_package_details_list(
    s: &mut dyn ShapeSerializer,
    member: &Schema,
    page: &[PackageDetails],
) -> Result<(), SerdeError> {
    s.write_list(member, &|items| {
        for record in page {
            items.write_struct(member, &PackageDetailsRecord(record))?;
        }
        Ok(())
    })
}

/// Write the one association record an answer carries, where it carries one.
fn write_domain_package_details(
    s: &mut dyn ShapeSerializer,
    member: &Schema,
    held: &Option<DomainPackageDetails>,
) -> Result<(), SerdeError> {
    if let Some(record) = held {
        s.write_struct(member, &DomainPackageDetailsRecord(record))?;
    }
    Ok(())
}

/// Write one page of association records.
fn write_domain_package_details_list(
    s: &mut dyn ShapeSerializer,
    member: &Schema,
    page: &[DomainPackageDetails],
) -> Result<(), SerdeError> {
    s.write_list(member, &|items| {
        for record in page {
            items.write_struct(member, &DomainPackageDetailsRecord(record))?;
        }
        Ok(())
    })
}

/// `CreatePackage`'s answer: the created package's record.
pub struct CreatePackageAnswer(pub CreatePackageOutput);

impl SerializableStruct for CreatePackageAnswer {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        let m = member(
            CREATE_PACKAGE_OUTPUT_SCHEMA,
            "CreatePackageResponse",
            "PackageDetails",
        )?;
        write_package_details(s, m, &self.0.package_details)
    }
}

/// `UpdatePackage`'s answer: the revised package's record.
pub struct UpdatePackageAnswer(pub UpdatePackageOutput);

impl SerializableStruct for UpdatePackageAnswer {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        let m = member(
            UPDATE_PACKAGE_OUTPUT_SCHEMA,
            "UpdatePackageResponse",
            "PackageDetails",
        )?;
        write_package_details(s, m, &self.0.package_details)
    }
}

/// `DescribePackages`'s answer: one page of the packages visible to the account, and
/// the token the next page is asked for with.
pub struct DescribePackagesAnswer(pub DescribePackagesOutput);

impl SerializableStruct for DescribePackagesAnswer {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        let m = |name: &str| {
            member(
                DESCRIBE_PACKAGES_OUTPUT_SCHEMA,
                "DescribePackagesResponse",
                name,
            )
        };
        if let Some(page) = self.0.package_details_list.as_deref() {
            write_package_details_list(s, m("PackageDetailsList")?, page)?;
        }
        write_text(s, m("NextToken")?, &self.0.next_token)
    }
}

/// `AssociatePackage`'s answer: the association's record.
pub struct AssociatePackageAnswer(pub AssociatePackageOutput);

impl SerializableStruct for AssociatePackageAnswer {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        let m = member(
            ASSOCIATE_PACKAGE_OUTPUT_SCHEMA,
            "AssociatePackageResponse",
            "DomainPackageDetails",
        )?;
        write_domain_package_details(s, m, &self.0.domain_package_details)
    }
}

/// `ListPackagesForDomain`'s answer: one page of a domain's associations.
pub struct ListPackagesForDomainAnswer(pub ListPackagesForDomainOutput);

impl SerializableStruct for ListPackagesForDomainAnswer {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        let m = |name: &str| {
            member(
                LIST_PACKAGES_FOR_DOMAIN_OUTPUT_SCHEMA,
                "ListPackagesForDomainResponse",
                name,
            )
        };
        if let Some(page) = self.0.domain_package_details_list.as_deref() {
            write_domain_package_details_list(s, m("DomainPackageDetailsList")?, page)?;
        }
        write_text(s, m("NextToken")?, &self.0.next_token)
    }
}

/// `ListDomainsForPackage`'s answer: one page of the domains a package is on.
pub struct ListDomainsForPackageAnswer(pub ListDomainsForPackageOutput);

impl SerializableStruct for ListDomainsForPackageAnswer {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        let m = |name: &str| {
            member(
                LIST_DOMAINS_FOR_PACKAGE_OUTPUT_SCHEMA,
                "ListDomainsForPackageResponse",
                name,
            )
        };
        if let Some(page) = self.0.domain_package_details_list.as_deref() {
            write_domain_package_details_list(s, m("DomainPackageDetailsList")?, page)?;
        }
        write_text(s, m("NextToken")?, &self.0.next_token)
    }
}
