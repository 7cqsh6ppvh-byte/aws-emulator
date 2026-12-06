// SPDX-License-Identifier: CC0-1.0

//! The element name IAM gives a SAML provider's KEY HASHES on the wire.
//!
//! HAND-WRITTEN, not rendered from the model: the model declares the member
//! (`GetSAMLProviderResponse$SAMLKeyHashes` targeting `SAMLKeyHashListType`,
//! `smithy_query(query="shape", shape="GetSAMLProviderResponse")`) and carries no `@xmlName`
//! for it, while IAM serves the list under the element `SAMLKeyHash` — one `<member>` per
//! issuer inside it, each pairing the issuer with its key hashes. On the awsQuery wire the
//! element name IS the member a client reads, so a response naming it after the Smithy
//! member leaves every reader of the key hashes — a relying party pinning the IdP's signing
//! material, a rotation check comparing the hash before and after an update — finding
//! nothing where the hashes are.
//!
//! `#[smithy_macros::smithy(shape = …)]` takes each member's element name from the model, so
//! a name the model does not carry cannot be declared through the derive: the member is
//! dropped from it (`unsupported = ["SAMLKeyHashes"]` on [`GetSAMLProviderOutput`]) and
//! written here instead, through a member schema that names its element. Everything else
//! about the member stays the model's — its shape id, its list layout (`<member>` items) and
//! the entry structure the model declares — so a later model refresh that carries the
//! `@xmlName` only has to put the member back on the derive and this wrapper disappears.

use super::*;

/// The `SAMLKeyHashes` member of a SAML provider's read, named on the wire as IAM names it.
///
/// Appended AFTER the member list the derive renders for `GetSAMLProviderResponse` (which,
/// with this member dropped from it, occupies indices 0..=9), the way every member this
/// crate writes beside a rendered shape is. The element is named `SAMLKeyHash`
/// (`with_xml_name`) while the member keeps the model's own name and shape id; the items
/// inside it keep the Smithy default `member`, which is the layout the model's wrapped list
/// has.
const M_SAML_KEY_HASHES: ::aws_smithy_schema::Schema = ::aws_smithy_schema::Schema::new_member(
    ::aws_smithy_schema::ShapeId::from_static(
        "com.amazonaws.iam#GetSAMLProviderResponse$SAMLKeyHashes",
        "com.amazonaws.iam",
        "SAMLKeyHashes",
    ),
    ::aws_smithy_schema::ShapeType::List,
    "SAMLKeyHashes",
    10,
)
.with_xml_name("SAMLKeyHash");

/// One SAML provider as `GetSAMLProvider` reports it: the modelled read
/// ([`GetSAMLProviderOutput`]) and the key hashes its metadata document publishes, written
/// under the element IAM names them by ([`M_SAML_KEY_HASHES`]).
#[derive(Debug, Clone, Default)]
pub struct ReportedSamlProvider {
    /// The provider, as the model declares the read of one.
    pub provider: GetSAMLProviderOutput,
    /// "The key hashes associated with the SAML provider, grouped by identity provider
    /// issuer" (`GetSAMLProviderResponse$SAMLKeyHashes`): one entry per issuer the stored
    /// metadata document names, empty for a document that publishes no key to identify.
    /// Reported either way, because the member is the report of what the document
    /// publishes.
    pub key_hashes: Vec<SAMLKeyHashEntry>,
}

impl ReportedSamlProvider {
    /// The schema of the read this type reports, which is the MODEL's own
    /// `GetSAMLProviderResponse` schema: the member beside it is written through
    /// [`M_SAML_KEY_HASHES`], so the shape identity — and with it the response element every
    /// protocol wraps the result in — stays the modelled one.
    pub const SCHEMA: ::aws_smithy_schema::Schema = GetSAMLProviderOutput::SCHEMA;
}

impl ::aws_smithy_schema::serde::SerializableStruct for ReportedSamlProvider {
    fn serialize_members(
        &self,
        serializer: &mut dyn ::aws_smithy_schema::serde::ShapeSerializer,
    ) -> ::std::result::Result<(), ::aws_smithy_schema::serde::SerdeError> {
        ::aws_smithy_schema::serde::SerializableStruct::serialize_members(
            &self.provider,
            serializer,
        )?;
        serializer.write_list(&M_SAML_KEY_HASHES, &|items| {
            for entry in &self.key_hashes {
                items.write_struct(&SAMLKeyHashEntry::SCHEMA, entry)?;
            }
            Ok(())
        })
    }
}
