// SPDX-License-Identifier: CC0-1.0

//! The unions this service models with a member whose value is the Smithy
//! prelude's `Unit` — written out by hand, because they are the shapes the stub
//! generator could not type.
//!
//! A `Unit` member carries no value: on the wire it is the empty object, and the
//! prelude shape it targets is not among the shapes this service's model spells
//! out, so `#[smithy_macros::smithy(union_for = ...)]` cannot classify it and
//! declines the whole union — and with it every operation that reaches one. Each
//! union below is therefore emitted the way that macro emits one: a member schema
//! per member (its index being its position in the model's member list), a
//! `SCHEMA` naming them in that order, and the `SerializableStruct` /
//! `DeserializableStruct` pair that writes exactly the member that is set and
//! reads exactly the member the wire carried.
//!
//! [`smithy_union`] is what keeps the five of them identical: the schema, the
//! arity rule ("a union carries exactly one member") and the member wiring are
//! written once, so no two of these unions can disagree about how a union is read
//! or written. Every union whose members the model DOES type stays on the
//! attribute macro, beside the operation that reaches it.
#![allow(unused_imports)]

use super::*;

smithy_macros::smithy_model!("smithy-model/com-amazonaws-credentialbrokercontrol-awstesseracontrolplane.json");

/// This service's Smithy namespace: the namespace of every shape id below.
const NAMESPACE: &str = "com.amazonaws.credentialbrokercontrol";

/// The `ShapeType` a union member's target shape is written and read as.
macro_rules! union_member_shape_type {
    (structure) => {
        ::aws_smithy_schema::ShapeType::Structure
    };
    (string) => {
        ::aws_smithy_schema::ShapeType::String
    };
}

/// Writes the value of the union member that is set.
macro_rules! union_member_write {
    (structure, $s:ident, $member:expr, $value:expr) => {
        $s.write_struct($member, $value)?
    };
    (string, $s:ident, $member:expr, $value:expr) => {
        $s.write_string($member, $value.as_str())?
    };
}

/// Reads the value of the union member the wire carried.
macro_rules! union_member_read {
    (structure, $d:ident, $member:expr, $ty:ty) => {
        <$ty as ::aws_smithy_schema_server::DeserializableStruct>::deserialize($d)?
    };
    (string, $d:ident, $member:expr, $ty:ty) => {
        $d.read_string($member)?
    };
}

/// Declare one Smithy union: its Rust enum, its schema, and its wire pair.
///
/// `$local` is the union's shape name in [`NAMESPACE`], each `@ $index` is the
/// member's position in the model's member list (which is the index the
/// deserializer dispatches on), and `$kind` is how the member's target shape goes
/// on the wire — `structure` for a structure (`Unit` among them, an object with no
/// members) and `string` for a string.
macro_rules! smithy_union {
    (
        $(#[$meta:meta])*
        pub enum $name:ident = $local:literal {
            $(
                $(#[$variant_meta:meta])*
                $variant:ident => $member_schema:ident : $member:literal @ $index:literal
                    as $kind:ident($ty:ty)
            ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone)]
        pub enum $name {
            $(
                $(#[$variant_meta])*
                $variant($ty),
            )+
        }

        #[allow(non_upper_case_globals)]
        impl $name {
            $(
                pub const $member_schema: ::aws_smithy_schema::Schema =
                    ::aws_smithy_schema::Schema::new_member(
                        ::aws_smithy_schema::ShapeId::from_static(
                            concat!("com.amazonaws.credentialbrokercontrol#", $local, "$", $member),
                            NAMESPACE,
                            $member,
                        ),
                        union_member_shape_type!($kind),
                        $member,
                        $index,
                    );
            )+

            pub const SCHEMA: ::aws_smithy_schema::Schema =
                ::aws_smithy_schema::Schema::new_struct(
                    ::aws_smithy_schema::ShapeId::from_static(
                        concat!("com.amazonaws.credentialbrokercontrol#", $local),
                        NAMESPACE,
                        $local,
                    ),
                    ::aws_smithy_schema::ShapeType::Union,
                    &[$(&Self::$member_schema,)+],
                );
        }

        impl ::aws_smithy_schema::serde::SerializableStruct for $name {
            fn serialize_members(
                &self,
                s: &mut dyn ::aws_smithy_schema::serde::ShapeSerializer,
            ) -> ::std::result::Result<(), ::aws_smithy_schema::serde::SerdeError> {
                match self {
                    $(
                        Self::$variant(value) => {
                            union_member_write!($kind, s, &Self::$member_schema, value)
                        }
                    )+
                }
                Ok(())
            }
        }

        impl ::aws_smithy_schema_server::DeserializableStruct for $name {
            fn deserialize(
                d: &mut dyn ::aws_smithy_schema::serde::ShapeDeserializer,
            ) -> ::std::result::Result<Self, ::aws_smithy_schema::serde::SerdeError> {
                let mut read: Option<Self> = None;
                d.read_struct(&Self::SCHEMA, &mut |member, d| {
                    match member.member_index() {
                        $(
                            Some($index) => {
                                // A union carries EXACTLY one member, so a second
                                // member on the wire is ambiguous: refusing it is
                                // the only place that arity can be enforced, since
                                // by the time a handler runs the duplicate is
                                // already unrecoverable.
                                if read.is_some() {
                                    return ::std::result::Result::Err(
                                        more_than_one_member_set($local),
                                    );
                                }
                                read = Some(Self::$variant(union_member_read!(
                                    $kind,
                                    d,
                                    &Self::$member_schema,
                                    $ty
                                )));
                            }
                        )+
                        _ => {}
                    }
                    Ok(())
                })?;
                read.ok_or_else(|| no_member_set($local))
            }
        }
    };
}

/// The deserialization failure for a union the wire carried more than one member of.
fn more_than_one_member_set(union: &str) -> ::aws_smithy_schema::serde::SerdeError {
    ::aws_smithy_schema::serde::SerdeError::custom(format!(
        "union '{union}' had more than one member set"
    ))
}

/// The deserialization failure for a union the wire carried no known member of.
fn no_member_set(union: &str) -> ::aws_smithy_schema::serde::SerdeError {
    ::aws_smithy_schema::serde::SerdeError::custom(format!("union '{union}' had no member set"))
}

/// A `Unit`-valued union member: no members, and the empty object on the wire.
///
/// Declared with `structure = "smithy.api#Unit"`, the shape every such member
/// targets: that key names the shape outright rather than resolving it in this
/// service's model, which is what lets a prelude shape the model does not spell
/// out be declared at all. A struct with no fields needs no member list and no
/// model lookup. One type per member keeps each union's variants distinct in Rust.
macro_rules! unit_member {
    ($(#[$meta:meta])* pub struct $name:ident;) => {
        $(#[$meta])*
        #[smithy_macros::smithy(structure = "smithy.api#Unit")]
        #[derive(Debug, Clone, Default, PartialEq, Eq)]
        pub struct $name {}
    };
}

unit_member! {
    /// `EncryptionConfiguration$serviceManaged`: encryption with a key the service
    /// manages, which "takes no parameters".
    pub struct ServiceManagedEncryption;
}

unit_member! {
    /// `ProviderEncryptionConfiguration$inheritFromPool`: "Inherit the parent
    /// pool's encryption configuration."
    pub struct InheritPoolEncryption;
}

unit_member! {
    /// `SubjectTokenSourceConfiguration$iamIdentityCenter`: "Use the identity in
    /// the caller's IAM Identity Center session as the subject."
    pub struct IamIdentityCenterSubjectTokenSource;
}

unit_member! {
    /// `TokenExchangeRequesterConfigurationInput$noClient` and its output twin:
    /// "Send no client credentials on the exchange request. Takes no parameters."
    pub struct NoTokenExchangeRequesterClient;
}

unit_member! {
    /// The output twin of [`NoTokenExchangeRequesterClient`]: a separate type so
    /// the input and the output union each own their variant's value.
    pub struct NoTokenExchangeRequesterClientOutput;
}

smithy_union! {
    /// How a pool's cached tokens are encrypted at rest: with a customer managed
    /// KMS key, or with a key the service manages.
    ///
    /// Compared for equality because an idempotent create has to decide whether a
    /// replayed `clientToken` carried the same request.
    #[derive(PartialEq, Eq)]
    pub enum EncryptionConfiguration = "EncryptionConfiguration" {
        CustomerManaged => M_CUSTOMER_MANAGED: "customerManaged" @ 0
            as structure(CustomerManagedEncryption),
        ServiceManaged => M_SERVICE_MANAGED: "serviceManaged" @ 1
            as structure(ServiceManagedEncryption),
    }
}

smithy_union! {
    /// How ONE credential provider's cached tokens are encrypted at rest: with a
    /// customer managed key of its own, or with whatever the parent pool uses.
    pub enum ProviderEncryptionConfiguration = "ProviderEncryptionConfiguration" {
        CustomerManaged => M_CUSTOMER_MANAGED: "customerManaged" @ 0
            as structure(CustomerManagedEncryption),
        InheritFromPool => M_INHERIT_FROM_POOL: "inheritFromPool" @ 1
            as structure(InheritPoolEncryption),
    }
}

smithy_union! {
    /// Where an on-behalf-of token exchange gets its subject token.
    pub enum SubjectTokenSourceConfiguration = "SubjectTokenSourceConfiguration" {
        IamIdentityCenter => M_IAM_IDENTITY_CENTER: "iamIdentityCenter" @ 0
            as structure(IamIdentityCenterSubjectTokenSource),
        CredentialProvider => M_CREDENTIAL_PROVIDER: "credentialProvider" @ 1
            as string(String),
        CredentialProviderSelf => M_CREDENTIAL_PROVIDER_SELF: "credentialProviderSelf" @ 2
            as structure(CredentialBrokerSelfSubjectTokenSource),
    }
}

smithy_union! {
    /// How a provider authenticates to the authorization server when it makes a
    /// token-exchange request, as a create or an update supplies it.
    pub enum TokenExchangeRequesterConfigurationInput = "TokenExchangeRequesterConfigurationInput" {
        RequesterClientAuthenticationConfiguration => M_REQUESTER_CLIENT_AUTHENTICATION_CONFIGURATION:
            "requesterClientAuthenticationConfiguration" @ 0
            as structure(ClientAuthenticationConfigurationInput),
        NoClient => M_NO_CLIENT: "noClient" @ 1
            as structure(NoTokenExchangeRequesterClient),
    }
}

smithy_union! {
    /// The same choice as stored, with any client secret reported as the ARN of
    /// the secret holding it rather than as a value.
    pub enum TokenExchangeRequesterConfigurationOutput = "TokenExchangeRequesterConfigurationOutput" {
        RequesterClientAuthenticationConfiguration => M_REQUESTER_CLIENT_AUTHENTICATION_CONFIGURATION:
            "requesterClientAuthenticationConfiguration" @ 0
            as structure(ClientAuthenticationConfigurationOutput),
        NoClient => M_NO_CLIENT: "noClient" @ 1
            as structure(NoTokenExchangeRequesterClientOutput),
    }
}
