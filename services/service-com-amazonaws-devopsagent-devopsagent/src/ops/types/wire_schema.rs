// SPDX-License-Identifier: CC0-1.0

//! The schema and the codec a structure of this service needs when it carries a member
//! the checked-in model does not declare.
//!
//! WHY THIS MODULE EXISTS. This service reports who an asset belongs to: `Asset$creator`,
//! the identity that created it, and `Asset$editor`, the identity that last changed it —
//! each an object carrying that identity's `uid` and a `displayName` for the kind of
//! identity it is. The checked-in model declares neither member, nor the structure they
//! target (`smithy_query(query="shape", shape="Asset")` lists `assetId`, `assetType`,
//! `metadata`, `version`, `createdAt` and `updatedAt`, and nothing else), and the recorded
//! responses are the only statement of them.
//!
//! `vendor/smithy-macros` builds a structure's schema and codec from the model alone: it
//! requires one Rust field per modelled member and refuses a field the model has no member
//! for, so a structure carrying an unmodelled member cannot be derived at all. `vendor/` is
//! read-only from inside the emulator, so such a structure names its own members here. The
//! macros below emit, for one structure, exactly what `#[smithy_macros::smithy(shape =
//! ...)]` emits — one `M_<MEMBER>` member schema per member (index = that member's position
//! in the structure's member list), a `SCHEMA` naming them in that order, the
//! `<SHAPE>_SCHEMA` static and the `SerializableStruct`/`DeserializableStruct` pair — with
//! the modelled members first, in the model's own order, and the unmodelled ones after
//! them.
//!
//! A structure the model DOES declare every member of stays on the derive, which is what
//! keeps its member names, indices and ordering owned by `smithy-model/*.json`. Nothing
//! here decides the FORM a value crosses the wire in either: an asset-plane instant is
//! reported as epoch seconds (restJson1's default for a `Timestamp` the model pins no
//! format on) at the resolution `crate::state::to_epoch_seconds` gives it, and a member
//! whose model DOES declare the `date-time` form is corrected at the protocol seam
//! (`crate::service`, through `::service_common::date_time_json`), which is where that
//! correction lives for every service of this class — not here, and not per shape.
//!
//! REMOVE THIS MODULE once the model declares the attribution members: put
//! `#[smithy_macros::smithy(shape = ...)]` back on the structures that carry them and
//! delete the macros. `tests/all/asset_wire_projection.rs` pins what every asset response
//! carries, so it fails if a member stops reaching the wire.
//!
//! WHAT IS DELIBERATELY ABSENT, for the reasons the same remedy states in the two services
//! that write a shape's schema out for the timestamp form
//! (`services/service-com-amazonaws-dataexchange-dataexchange/src/ops/types/date_time_wire.rs`
//! and
//! `services/service-com-amazonaws-codeguruprofiler-codeguruprofiler/src/ops/types/date_time_wire.rs`):
//!
//! * Constraint traits (`@length`, `@pattern`, …). The validating walk that enforces them
//!   runs on operation INPUTS only, and every structure built with these macros is
//!   output-only, so the macro's captured constraints would be inert here too.
//! * Map/list sub-member schemas (`.with_list_member(..)`). Only the XML codecs read them,
//!   to name an element; this service's sole protocol is restJson1.
//! * `@xmlName`/`@jsonName`/HTTP bindings. No member of the structures below declares any:
//!   each one's wire name IS its member name.
//!
//! The structures that need these macros are spread across this service's per-operation
//! `types/` modules, where each shape is declared exactly once, so `types/mod.rs` pulls
//! this module in with `#[macro_use]` — ahead of those modules, which is what puts these
//! macros in their textual scope. They are NOT `#[macro_export]`ed: `src/ops/mod.rs`
//! reaches `types` through an `include!`, so a `macro_rules!` declared under it counts as
//! macro-expanded and cannot be named by an absolute `$crate::` path (rust-lang #52234).
//! That is also why the macro set is per-crate rather than shared: the same house pattern
//! is written out in
//! `services/service-com-amazonaws-appconfig-amazonappconfig/src/ops/types/shared_types.rs`
//! (`ac_schema_and_codec!`) and
//! `services/service-com-amazonaws-amplifyuibuilder-amplifyuibuilder/src/ops/types/shared_types.rs`
//! (`schema_and_codec_for!`). Hoisting it into a shared crate is worth doing once a macro
//! declared outside this `include!` can be named from inside it.

/// The `ShapeType` one member kind names. Mirrors the vendored codegen's
/// `codegen::shape_type_ident`.
macro_rules! devops_shape_type {
    (string) => {
        ::aws_smithy_schema::ShapeType::String
    };
    (integer) => {
        ::aws_smithy_schema::ShapeType::Integer
    };
    (document) => {
        ::aws_smithy_schema::ShapeType::Document
    };
    (timestamp) => {
        ::aws_smithy_schema::ShapeType::Timestamp
    };
    (struct_of) => {
        ::aws_smithy_schema::ShapeType::Structure
    };
}

/// One member's schema, as the vendored codegen would emit it.
///
/// `$kind` is the member's shape kind — `string`, `integer`, `document`, `timestamp` or
/// `struct_of(T)`.
macro_rules! devops_member_schema {
    ($ns:literal, $local:literal, $wire:literal, $idx:literal, $kind:tt $(($inner:ty))?) => {
        ::aws_smithy_schema::Schema::new_member(
            ::aws_smithy_schema::ShapeId::from_static(
                concat!($ns, "#", $local, "$", $wire),
                $ns,
                $wire,
            ),
            devops_shape_type!($kind),
            $wire,
            $idx,
        )
    };
}

/// Write one member, as the vendored codegen's `codegen::emit_write` does for that kind: a
/// structure is written through `write_struct` against the MEMBER's own schema.
macro_rules! devops_write_member {
    ($s:ident, $m:expr, $v:expr, string) => {
        $s.write_string($m, $v.as_str())?;
    };
    ($s:ident, $m:expr, $v:expr, integer) => {
        $s.write_integer($m, *$v)?;
    };
    ($s:ident, $m:expr, $v:expr, document) => {
        $s.write_document($m, $v)?;
    };
    ($s:ident, $m:expr, $v:expr, timestamp) => {
        $s.write_timestamp($m, $v)?;
    };
    ($s:ident, $m:expr, $v:expr, struct_of($inner:ty)) => {
        $s.write_struct($m, $v)?;
    };
}

/// Read one member, as the vendored codegen's `codegen::emit_read` does for that kind.
///
/// Nesting DEPTH is bounded by the codec itself, which refuses a body nesting deeper than
/// its own limit, and the body's SIZE by the cap the server reads a request with.
macro_rules! devops_read_member {
    ($d:ident, $m:expr, string) => {
        $d.read_string($m)?
    };
    ($d:ident, $m:expr, integer) => {
        $d.read_integer($m)?
    };
    ($d:ident, $m:expr, document) => {
        $d.read_document($m)?
    };
    ($d:ident, $m:expr, timestamp) => {
        $d.read_timestamp($m)?
    };
    ($d:ident, $m:expr, struct_of($inner:ty)) => {
        <$inner as ::aws_smithy_schema_server::DeserializableStruct>::deserialize($d)?
    };
}

/// Write a member only when it belongs in the body: a `@required` member always (`req`),
/// and an `Option` one when it is `Some` (`opt`).
macro_rules! devops_write_present_member {
    ($s:ident, $this:ident, $m:path, $field:ident, req, $($kind:tt)+) => {
        devops_write_member!($s, &$m, (&$this.$field), $($kind)+);
    };
    ($s:ident, $this:ident, $m:path, $field:ident, opt, $($kind:tt)+) => {
        if let ::std::option::Option::Some(__v) = $this.$field.as_ref() {
            devops_write_member!($s, &$m, __v, $($kind)+);
        }
    };
}

/// The value a read slot contributes to the struct: a `@required` member absent from the
/// wire is refused by name, and an optional one stays `None`.
macro_rules! devops_member_value {
    ($slot:ident, $wire:literal, req) => {
        $slot.ok_or_else(|| ::aws_smithy_schema_server::missing_member($wire))?
    };
    ($slot:ident, $wire:literal, opt) => {
        $slot
    };
}

/// The schema, the serializer and the deserializer for one structure, from its member
/// list: everything `#[smithy_macros::smithy(shape = ...)]` emits for an output shape,
/// with a member the model does not declare able to be served.
///
/// The `DeserializableStruct` half is reproduced because a structure nested in a
/// still-derived one (the `asset` of `GetAssetResponse`, an entry of `AssetList`) is named
/// by the derive's own read code, which requires the bound; the server itself deserializes
/// only `Operation::Input`.
///
/// Each member entry is `(CONST, field, "wireName", index, presence, kind)`. The modelled
/// members come first, in the order `smithy_query(query="shape", shape=...)` lists them in
/// and the order the struct declares its fields in; a member the model does not declare
/// follows them.
macro_rules! devops_schema_and_codec {
    (
        $ty:ident, $schema_static:ident, $shape:literal, $ns:literal, $local:literal,
        $( ( $cname:ident, $field:ident, $wire:literal, $idx:literal, $presence:tt, $($kind:tt)+ ) ),+ $(,)?
    ) => {
        #[allow(non_upper_case_globals)]
        impl $ty {
            $(
                pub const $cname: ::aws_smithy_schema::Schema =
                    devops_member_schema!($ns, $local, $wire, $idx, $($kind)+);
            )+

            pub const SCHEMA: ::aws_smithy_schema::Schema =
                ::aws_smithy_schema::Schema::new_struct(
                    ::aws_smithy_schema::ShapeId::from_static($shape, $ns, $local),
                    ::aws_smithy_schema::ShapeType::Structure,
                    &[$(&Self::$cname,)+],
                );
        }

        pub static $schema_static: &::aws_smithy_schema::Schema = &$ty::SCHEMA;

        impl ::aws_smithy_schema::serde::SerializableStruct for $ty {
            fn serialize_members(
                &self,
                s: &mut dyn ::aws_smithy_schema::serde::ShapeSerializer,
            ) -> ::std::result::Result<(), ::aws_smithy_schema::serde::SerdeError> {
                $(
                    devops_write_present_member!(
                        s, self, Self::$cname, $field, $presence, $($kind)+
                    );
                )+
                Ok(())
            }
        }

        impl ::aws_smithy_schema_server::DeserializableStruct for $ty {
            fn deserialize(
                d: &mut dyn ::aws_smithy_schema::serde::ShapeDeserializer,
            ) -> ::std::result::Result<Self, ::aws_smithy_schema::serde::SerdeError> {
                $( let mut $field = ::std::option::Option::None; )+
                d.read_struct(&Self::SCHEMA, &mut |member, d| {
                    match member.member_index() {
                        $(
                            ::std::option::Option::Some($idx) => {
                                $field = ::std::option::Option::Some(
                                    devops_read_member!(d, &Self::$cname, $($kind)+),
                                );
                            }
                        )+
                        _ => {}
                    }
                    Ok(())
                })?;
                Ok(Self {
                    $( $field: devops_member_value!($field, $wire, $presence) ),+
                })
            }
        }
    };
}
