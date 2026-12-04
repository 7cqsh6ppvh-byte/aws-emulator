// SPDX-License-Identifier: CC0-1.0

//! The schema and the codec a structure of this service needs when one of its members
//! carries `@timestampFormat("date-time")`.
//!
//! # The rule
//!
//! A timestamp member whose model declares the `date-time` form travels on the JSON wire as
//! an RFC 3339 / ISO 8601 date-time STRING, never as the epoch-seconds NUMBER the
//! `restJson1` protocol defaults to. Every timestamp of this service's API targets
//! `__timestampIso8601`, a `timestamp` shape carrying that trait
//! (`smithy_query(query="shape",shape="SignalMapSummary",
//! model_path="services/service-com-amazonaws-medialive-medialive/smithy-model/com-amazonaws-medialive-medialive.json")`
//! reports `"timestampFormat": "date-time"` on each one).
//!
//! # Why this module exists
//!
//! The JSON codec resolves a timestamp's wire form from the MEMBER schema alone
//! (`vendor/smithy-schema-server/src/json.rs`'s `read_timestamp` / `write_timestamp` read
//! `Schema::timestamp_format()`) and falls back to the protocol default when the member
//! schema reports no format. `vendor/smithy-macros` captures a member's wire name, its
//! `@jsonName`, its HTTP binding and its constraint traits, but it never emits
//! `.with_timestamp_format(..)`, so a schema it derives for such a member reports no format
//! at all and the instant goes out as a bare number no generated client can read.
//!
//! `vendor/` is read-only from inside the emulator, so the correction is made on the
//! service side: the shapes that carry one of these members have their schema and codec
//! written out, with the one chain call the codegen omits, by the macros below.
//!
//! # Why HERE and not in `src/ops/types/`
//!
//! Every file under `src/ops/types/` is rendered from the model and REWRITTEN by the next
//! model update, which silently takes these macros back out — which is exactly what
//! happened the last time this service's model was refreshed: the definitions lived in
//! `types/shared_types.rs`, the update rewrote that file from the model, and every shape
//! that invokes them stopped compiling. `src/service.rs` and the modules it declares are
//! emitted once and never regenerated, so this is where a hand-written correction survives.
//!
//! The shapes themselves stay where the generator declares them, and each module that
//! writes one out imports the names below FROM HERE — `use crate::service::date_time_wire::…`
//! — so nothing it needs is reached through another generated module. The first arrangement
//! routed them through one `pub(crate) use` in `types/shared_types.rs`; the next refresh
//! rewrote that file and the build stopped again, because `shared_types` holds every shape
//! more than one operation reaches and so is the file model churn rewrites most often.
//! Naming the defining module directly removes that hop.
//!
//! # What is deliberately absent
//!
//! * Constraint traits (`@length`, `@pattern`, …). The validating walk that enforces them
//!   runs on operation INPUTS only, and every structure built here is output-only.
//! * The `@http` chain. The codegen bakes method and URI onto a shape only when it is an
//!   operation's input; none of these is one.
//! * `@xmlName` and list/map sub-member schemas. Only the XML codecs read them, and this
//!   service's sole protocol is restJson1.
//! * A deserializer, except on the shapes that need one: a response shape is only ever
//!   serialized by the server, while a summary shape is the ELEMENT of a list whose derived
//!   parent reads it through `DeserializableStruct`.
//! * Any fallible step. Nothing here parses, indexes, unwraps or panics: the macros expand
//!   to `const` schema builders and to the serializer/deserializer calls the codegen itself
//!   emits, where an absent `@required` member on the way in is RETURNED as
//!   `missing_member(..)` rather than panicked on.
//!
//! Remove this module when the vendored codegen learns `smithy.api#timestampFormat`: put
//! `#[smithy_macros::smithy(shape = ...)]` back on the structures that invoke these macros,
//! drop their imports of the names below, and keep only [`DATE_TIME_MEMBERS`].
//! `tests/all/timestamp_wire_form.rs` and `tests/all/date_time_members.rs` pin the wire form
//! and the member list, so both fail if the format stops reaching the wire.

/// This service's Smithy namespace, as the model spells it — stated once so no shape
/// written out against these macros can spell it differently.
pub(crate) const NAMESPACE: &str = "com.amazonaws.medialive";

/// Every member of this model that declares `@timestampFormat("date-time")`, by the
/// absolute member id its generated member schema carries (`"<namespace>#<Shape>$<member>"`).
///
/// This is the SELECTIVE list the protocol correction is built with, because this model
/// declares BOTH timestamp forms: every one of these members targets `__timestampIso8601`,
/// which carries `@timestampFormat("date-time")`, while `__timestamp` carries no format at
/// all and the one member targeting it — `DescribeInputDeviceThumbnailResponse$LastModified`,
/// bound to the `Last-Modified` HTTP header — must keep the form the protocol gives it
/// (`smithy_query(query="shape",shape="__timestampIso8601,__timestamp",
/// model_path="services/service-com-amazonaws-medialive-medialive/smithy-model/com-amazonaws-medialive-medialive.json")`).
///
/// A member whose schema is written out by hand below already carries its format, and the
/// correction never overrides a format a member declares, so naming it here changes
/// nothing; a member whose schema the codegen derived is the one it supplies the format for.
///
/// The list is a transcription of the model, so it is not trusted: the suite re-derives it
/// from the model file and fails if a member the model declares `date-time` on is missing
/// from it, or if a member it declares another form on is named here
/// (`tests/all/date_time_members.rs`).
pub const DATE_TIME_MEMBERS: &[&str] = &[
    "com.amazonaws.medialive#ChannelAlert$ClearedTimestamp",
    "com.amazonaws.medialive#ChannelAlert$SetTimestamp",
    "com.amazonaws.medialive#ChannelEngineVersionResponse$ExpirationDate",
    "com.amazonaws.medialive#CloudWatchAlarmTemplateGroupSummary$CreatedAt",
    "com.amazonaws.medialive#CloudWatchAlarmTemplateGroupSummary$ModifiedAt",
    "com.amazonaws.medialive#CloudWatchAlarmTemplateSummary$CreatedAt",
    "com.amazonaws.medialive#CloudWatchAlarmTemplateSummary$ModifiedAt",
    "com.amazonaws.medialive#ClusterAlert$ClearedTimestamp",
    "com.amazonaws.medialive#ClusterAlert$SetTimestamp",
    "com.amazonaws.medialive#CreateCloudWatchAlarmTemplateGroupResponse$CreatedAt",
    "com.amazonaws.medialive#CreateCloudWatchAlarmTemplateGroupResponse$ModifiedAt",
    "com.amazonaws.medialive#CreateCloudWatchAlarmTemplateResponse$CreatedAt",
    "com.amazonaws.medialive#CreateCloudWatchAlarmTemplateResponse$ModifiedAt",
    "com.amazonaws.medialive#CreateEventBridgeRuleTemplateGroupResponse$CreatedAt",
    "com.amazonaws.medialive#CreateEventBridgeRuleTemplateGroupResponse$ModifiedAt",
    "com.amazonaws.medialive#CreateEventBridgeRuleTemplateResponse$CreatedAt",
    "com.amazonaws.medialive#CreateEventBridgeRuleTemplateResponse$ModifiedAt",
    "com.amazonaws.medialive#CreateSignalMapResponse$CreatedAt",
    "com.amazonaws.medialive#CreateSignalMapResponse$LastDiscoveredAt",
    "com.amazonaws.medialive#CreateSignalMapResponse$ModifiedAt",
    "com.amazonaws.medialive#EventBridgeRuleTemplateGroupSummary$CreatedAt",
    "com.amazonaws.medialive#EventBridgeRuleTemplateGroupSummary$ModifiedAt",
    "com.amazonaws.medialive#EventBridgeRuleTemplateSummary$CreatedAt",
    "com.amazonaws.medialive#EventBridgeRuleTemplateSummary$ModifiedAt",
    "com.amazonaws.medialive#GetCloudWatchAlarmTemplateGroupResponse$CreatedAt",
    "com.amazonaws.medialive#GetCloudWatchAlarmTemplateGroupResponse$ModifiedAt",
    "com.amazonaws.medialive#GetCloudWatchAlarmTemplateResponse$CreatedAt",
    "com.amazonaws.medialive#GetCloudWatchAlarmTemplateResponse$ModifiedAt",
    "com.amazonaws.medialive#GetEventBridgeRuleTemplateGroupResponse$CreatedAt",
    "com.amazonaws.medialive#GetEventBridgeRuleTemplateGroupResponse$ModifiedAt",
    "com.amazonaws.medialive#GetEventBridgeRuleTemplateResponse$CreatedAt",
    "com.amazonaws.medialive#GetEventBridgeRuleTemplateResponse$ModifiedAt",
    "com.amazonaws.medialive#GetSignalMapResponse$CreatedAt",
    "com.amazonaws.medialive#GetSignalMapResponse$LastDiscoveredAt",
    "com.amazonaws.medialive#GetSignalMapResponse$ModifiedAt",
    "com.amazonaws.medialive#MultiplexAlert$ClearedTimestamp",
    "com.amazonaws.medialive#MultiplexAlert$SetTimestamp",
    "com.amazonaws.medialive#SignalMapSummary$CreatedAt",
    "com.amazonaws.medialive#SignalMapSummary$ModifiedAt",
    "com.amazonaws.medialive#StartDeleteMonitorDeploymentResponse$CreatedAt",
    "com.amazonaws.medialive#StartDeleteMonitorDeploymentResponse$LastDiscoveredAt",
    "com.amazonaws.medialive#StartDeleteMonitorDeploymentResponse$ModifiedAt",
    "com.amazonaws.medialive#StartMonitorDeploymentResponse$CreatedAt",
    "com.amazonaws.medialive#StartMonitorDeploymentResponse$LastDiscoveredAt",
    "com.amazonaws.medialive#StartMonitorDeploymentResponse$ModifiedAt",
    "com.amazonaws.medialive#StartUpdateSignalMapResponse$CreatedAt",
    "com.amazonaws.medialive#StartUpdateSignalMapResponse$LastDiscoveredAt",
    "com.amazonaws.medialive#StartUpdateSignalMapResponse$ModifiedAt",
    "com.amazonaws.medialive#Thumbnail$TimeStamp",
    "com.amazonaws.medialive#UpdateCloudWatchAlarmTemplateGroupResponse$CreatedAt",
    "com.amazonaws.medialive#UpdateCloudWatchAlarmTemplateGroupResponse$ModifiedAt",
    "com.amazonaws.medialive#UpdateCloudWatchAlarmTemplateResponse$CreatedAt",
    "com.amazonaws.medialive#UpdateCloudWatchAlarmTemplateResponse$ModifiedAt",
    "com.amazonaws.medialive#UpdateEventBridgeRuleTemplateGroupResponse$CreatedAt",
    "com.amazonaws.medialive#UpdateEventBridgeRuleTemplateGroupResponse$ModifiedAt",
    "com.amazonaws.medialive#UpdateEventBridgeRuleTemplateResponse$CreatedAt",
    "com.amazonaws.medialive#UpdateEventBridgeRuleTemplateResponse$ModifiedAt",
];

/// One member's schema, as the vendored codegen emits it: the member's own shape id, its
/// shape type, its wire name and its index in the model's member list, plus the
/// `@jsonName` key the model gives it.
///
/// `$shape_type` is an `aws_smithy_schema::ShapeType` variant — an `enum` shape is
/// `String`, which is how the codegen's own `shape_type_ident` classifies one.
macro_rules! member_of {
    ($local:literal, $member:literal, $json:literal, $shape_type:ident, $idx:literal) => {
        ::aws_smithy_schema::Schema::new_member(
            ::aws_smithy_schema::ShapeId::from_static(
                concat!("com.amazonaws.medialive#", $local, "$", $member),
                "com.amazonaws.medialive",
                $member,
            ),
            ::aws_smithy_schema::ShapeType::$shape_type,
            $member,
            $idx,
        )
        .with_json_name($json)
    };
}
pub(crate) use member_of;

/// A `@timestampFormat("date-time")` member: [`member_of`] with the `Timestamp` shape type
/// and the format the model declares, which is the one call the vendored codegen omits.
macro_rules! date_time_member_of {
    ($local:literal, $member:literal, $json:literal, $idx:literal) => {
        $crate::service::date_time_wire::member_of!($local, $member, $json, Timestamp, $idx)
            .with_timestamp_format(::aws_smithy_schema::traits::TimestampFormat::DateTime)
    };
}
pub(crate) use date_time_member_of;

/// The schema of one member of a structure written out below, from its member KIND.
///
/// The kinds are the ones this service's written-out shapes need: `string` (a `string` or
/// an `enum` shape, both string-encoded), `boolean`, `integer`, `double`, `date_time`,
/// `list_of_string`, `list_of_struct(T)`, `map_of_string`, `map_of_struct(T)` and
/// `struct_of(T)`.
macro_rules! member_schema {
    ($local:literal, $member:literal, $json:literal, $idx:literal, string) => {
        $crate::service::date_time_wire::member_of!($local, $member, $json, String, $idx)
    };
    ($local:literal, $member:literal, $json:literal, $idx:literal, boolean) => {
        $crate::service::date_time_wire::member_of!($local, $member, $json, Boolean, $idx)
    };
    ($local:literal, $member:literal, $json:literal, $idx:literal, integer) => {
        $crate::service::date_time_wire::member_of!($local, $member, $json, Integer, $idx)
    };
    ($local:literal, $member:literal, $json:literal, $idx:literal, double) => {
        $crate::service::date_time_wire::member_of!($local, $member, $json, Double, $idx)
    };
    ($local:literal, $member:literal, $json:literal, $idx:literal, date_time) => {
        $crate::service::date_time_wire::date_time_member_of!($local, $member, $json, $idx)
    };
    ($local:literal, $member:literal, $json:literal, $idx:literal, list_of_string) => {
        $crate::service::date_time_wire::member_of!($local, $member, $json, List, $idx)
    };
    ($local:literal, $member:literal, $json:literal, $idx:literal, list_of_struct($inner:ty)) => {
        $crate::service::date_time_wire::member_of!($local, $member, $json, List, $idx)
    };
    ($local:literal, $member:literal, $json:literal, $idx:literal, map_of_string) => {
        $crate::service::date_time_wire::member_of!($local, $member, $json, Map, $idx)
    };
    ($local:literal, $member:literal, $json:literal, $idx:literal, map_of_struct($inner:ty)) => {
        $crate::service::date_time_wire::member_of!($local, $member, $json, Map, $idx)
    };
    ($local:literal, $member:literal, $json:literal, $idx:literal, struct_of($inner:ty)) => {
        $crate::service::date_time_wire::member_of!($local, $member, $json, Structure, $idx)
    };
}
pub(crate) use member_schema;

/// Write one member, as the vendored codegen's `emit_write` does for that kind.
macro_rules! write_member {
    ($s:ident, $m:expr, $v:expr, string) => { $s.write_string($m, $v.as_str())?; };
    ($s:ident, $m:expr, $v:expr, date_time) => { $s.write_timestamp($m, $v)?; };
    ($s:ident, $m:expr, $v:expr, boolean) => { $s.write_boolean($m, *$v)?; };
    ($s:ident, $m:expr, $v:expr, integer) => { $s.write_integer($m, *$v)?; };
    ($s:ident, $m:expr, $v:expr, double) => { $s.write_double($m, *$v)?; };
    ($s:ident, $m:expr, $v:expr, struct_of($inner:ty)) => { $s.write_struct($m, $v)?; };
    ($s:ident, $m:expr, $v:expr, list_of_string) => {
        $s.write_list($m, &|__sl| {
            for __it in $v.iter() {
                __sl.write_string($m, __it.as_str())?;
            }
            Ok(())
        })?;
    };
    // A structure element is written against the ELEMENT shape's own `SCHEMA`, which is
    // what the codegen does for this kind.
    ($s:ident, $m:expr, $v:expr, list_of_struct($inner:ty)) => {
        $s.write_list($m, &|__sl| {
            for __it in $v.iter() {
                __sl.write_struct(&<$inner>::SCHEMA, __it)?;
            }
            Ok(())
        })?;
    };
    // A map writes each entry as the codegen does: the key as a string, then the value,
    // both against the MEMBER's own schema.
    ($s:ident, $m:expr, $v:expr, map_of_string) => {
        $s.write_map($m, &|__sm| {
            for (__k, __mv) in $v.iter() {
                __sm.write_string($m, __k.as_str())?;
                __sm.write_string($m, __mv.as_str())?;
            }
            Ok(())
        })?;
    };
    ($s:ident, $m:expr, $v:expr, map_of_struct($inner:ty)) => {
        $s.write_map($m, &|__sm| {
            for (__k, __mv) in $v.iter() {
                __sm.write_string($m, __k.as_str())?;
                __sm.write_struct($m, __mv)?;
            }
            Ok(())
        })?;
    };
}
pub(crate) use write_member;

/// Write a member only when the value is there: a `@required` member (a bare Rust field)
/// always, an `Option` one when it is `Some` — the codegen's own `is_option` split.
macro_rules! write_present_member {
    ($s:ident, $this:ident, $m:path, $field:ident, req, $($kind:tt)+) => {
        $crate::service::date_time_wire::write_member!($s, &$m, (&$this.$field), $($kind)+);
    };
    ($s:ident, $this:ident, $m:path, $field:ident, opt, $($kind:tt)+) => {
        if let ::std::option::Option::Some(__v) = $this.$field.as_ref() {
            $crate::service::date_time_wire::write_member!($s, &$m, __v, $($kind)+);
        }
    };
}
pub(crate) use write_present_member;

/// Read one member, as the vendored codegen's `emit_read` does for that kind.
///
/// Element and entry COUNTS are bounded by the request body the server already reads with
/// a cap, and nesting DEPTH by the codec itself, whose `read_struct`/`read_list`/`read_map`
/// take a depth guard and refuse a body nesting past their own maximum.
macro_rules! read_member {
    ($d:ident, $m:expr, string) => { $d.read_string($m)? };
    ($d:ident, $m:expr, date_time) => { $d.read_timestamp($m)? };
    ($d:ident, $m:expr, boolean) => { $d.read_boolean($m)? };
    ($d:ident, $m:expr, integer) => { $d.read_integer($m)? };
    ($d:ident, $m:expr, double) => { $d.read_double($m)? };
    ($d:ident, $m:expr, struct_of($inner:ty)) => {
        <$inner as ::aws_smithy_schema_server::DeserializableStruct>::deserialize($d)?
    };
    ($d:ident, $m:expr, list_of_string) => {{
        let mut __out: ::std::vec::Vec<::std::string::String> = ::std::vec::Vec::new();
        $d.read_list($m, &mut |__dl| {
            __out.push(__dl.read_string($m)?);
            Ok(())
        })?;
        __out
    }};
    ($d:ident, $m:expr, list_of_struct($inner:ty)) => {{
        let mut __out: ::std::vec::Vec<$inner> = ::std::vec::Vec::new();
        $d.read_list($m, &mut |__dl| {
            __out.push(
                <$inner as ::aws_smithy_schema_server::DeserializableStruct>::deserialize(__dl)?,
            );
            Ok(())
        })?;
        __out
    }};
    ($d:ident, $m:expr, map_of_string) => {{
        let mut __out: ::std::collections::HashMap<
            ::std::string::String,
            ::std::string::String,
        > = ::std::collections::HashMap::new();
        $d.read_map($m, &mut |__k, __dm| {
            let __value = __dm.read_string($m)?;
            __out.insert(__k, __value);
            Ok(())
        })?;
        __out
    }};
    ($d:ident, $m:expr, map_of_struct($inner:ty)) => {{
        let mut __out: ::std::collections::HashMap<::std::string::String, $inner> =
            ::std::collections::HashMap::new();
        $d.read_map($m, &mut |__k, __dm| {
            let __value =
                <$inner as ::aws_smithy_schema_server::DeserializableStruct>::deserialize(__dm)?;
            __out.insert(__k, __value);
            Ok(())
        })?;
        __out
    }};
}
pub(crate) use read_member;

/// The value a read slot contributes to the struct: a `@required` member absent from the
/// wire is refused by name, an optional one stays `None`.
macro_rules! member_value {
    ($slot:ident, $member:literal, req) => {
        $slot.ok_or_else(|| ::aws_smithy_schema_server::missing_member($member))?
    };
    ($slot:ident, $member:literal, opt) => {
        $slot
    };
}
pub(crate) use member_value;

/// The member schemas, the `SCHEMA` naming them in the model's order, the `<SHAPE>_SCHEMA`
/// static an operation's `OUTPUT_SCHEMA` points at, and the `SerializableStruct` impl for
/// one structure.
///
/// Each member entry is
/// `(CONST, field, "Member", "jsonName", index, req|opt, kind)`, given in the model's
/// member order — the order `smithy_query(query="shape", shape=...)` lists them in and the
/// order each struct declares its fields in.
macro_rules! schema_and_serializer {
    (
        $ty:ident, $schema_static:ident, $local:literal,
        $( (
            $cname:ident, $field:ident, $member:literal, $json:literal, $idx:literal,
            $presence:tt, $($kind:tt)+
        ) ),+ $(,)?
    ) => {
        impl $ty {
            $(
                pub const $cname: ::aws_smithy_schema::Schema =
                    $crate::service::date_time_wire::member_schema!(
                        $local, $member, $json, $idx, $($kind)+
                    );
            )+

            pub const SCHEMA: ::aws_smithy_schema::Schema =
                ::aws_smithy_schema::Schema::new_struct(
                    ::aws_smithy_schema::ShapeId::from_static(
                        concat!("com.amazonaws.medialive#", $local),
                        $crate::service::date_time_wire::NAMESPACE,
                        $local,
                    ),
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
                    $crate::service::date_time_wire::write_present_member!(
                        s, self, Self::$cname, $field, $presence, $($kind)+
                    );
                )+
                Ok(())
            }
        }
    };
}
pub(crate) use schema_and_serializer;

/// The `DeserializableStruct` impl for a structure whose schema [`schema_and_serializer`]
/// already wrote out — needed only where the shape is read back, which for this service is
/// a summary shape that is the ELEMENT of a list its derived parent reads.
macro_rules! deserializer_for {
    (
        $ty:ident,
        $( (
            $cname:ident, $field:ident, $member:literal, $idx:literal, $presence:tt,
            $($kind:tt)+
        ) ),+ $(,)?
    ) => {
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
                                    $crate::service::date_time_wire::read_member!(
                                        d, &Self::$cname, $($kind)+
                                    ),
                                );
                            }
                        )+
                        _ => {}
                    }
                    Ok(())
                })?;
                Ok(Self {
                    $(
                        $field: $crate::service::date_time_wire::member_value!(
                            $field, $member, $presence
                        )
                    ),+
                })
            }
        }
    };
}
pub(crate) use deserializer_for;

/// A template-group SUMMARY shape — `EventBridgeRuleTemplateGroupSummary` and
/// `CloudWatchAlarmTemplateGroupSummary`, which are member for member the same shape
/// (`smithy_query(query="shape",
/// shape="EventBridgeRuleTemplateGroupSummary,CloudWatchAlarmTemplateGroupSummary")`).
///
/// `CreatedAt` and `ModifiedAt` are the `date-time` members this is written out for. It
/// carries a deserializer: each is the element of its list operation's response list, which
/// the derive on that response reads through `DeserializableStruct`.
macro_rules! template_group_summary {
    ($ty:ident, $schema_static:ident, $local:literal) => {
        $crate::service::date_time_wire::schema_and_serializer!(
            $ty,
            $schema_static,
            $local,
            (M_ARN, arn, "Arn", "arn", 0, req, string),
            (M_CREATED_AT, created_at, "CreatedAt", "createdAt", 1, req, date_time),
            (M_DESCRIPTION, description, "Description", "description", 2, opt, string),
            (M_ID, id, "Id", "id", 3, req, string),
            (M_MODIFIED_AT, modified_at, "ModifiedAt", "modifiedAt", 4, opt, date_time),
            (M_NAME, name, "Name", "name", 5, req, string),
            (M_TAGS, tags, "Tags", "tags", 6, opt, map_of_string),
            (
                M_TEMPLATE_COUNT, template_count, "TemplateCount", "templateCount", 7, req,
                integer
            ),
        );
        $crate::service::date_time_wire::deserializer_for!(
            $ty,
            (M_ARN, arn, "Arn", 0, req, string),
            (M_CREATED_AT, created_at, "CreatedAt", 1, req, date_time),
            (M_DESCRIPTION, description, "Description", 2, opt, string),
            (M_ID, id, "Id", 3, req, string),
            (M_MODIFIED_AT, modified_at, "ModifiedAt", 4, opt, date_time),
            (M_NAME, name, "Name", 5, req, string),
            (M_TAGS, tags, "Tags", 6, opt, map_of_string),
            (M_TEMPLATE_COUNT, template_count, "TemplateCount", 7, req, integer),
        );
    };
}
pub(crate) use template_group_summary;

/// A template-group RESPONSE shape — the `Get`/`Create`/`Update` response of both the
/// eventbridge rule template group and the cloudwatch alarm template group, which are
/// member for member one shape (`smithy_query(query="shape",
/// shape="GetEventBridgeRuleTemplateGroupResponse,GetCloudWatchAlarmTemplateGroupResponse")`).
///
/// `CreatedAt` and `ModifiedAt` are the `date-time` members this is written out for.
macro_rules! template_group_response {
    ($ty:ident, $schema_static:ident, $local:literal) => {
        $crate::service::date_time_wire::schema_and_serializer!(
            $ty,
            $schema_static,
            $local,
            (M_ARN, arn, "Arn", "arn", 0, opt, string),
            (M_CREATED_AT, created_at, "CreatedAt", "createdAt", 1, opt, date_time),
            (M_DESCRIPTION, description, "Description", "description", 2, opt, string),
            (M_ID, id, "Id", "id", 3, opt, string),
            (M_MODIFIED_AT, modified_at, "ModifiedAt", "modifiedAt", 4, opt, date_time),
            (M_NAME, name, "Name", "name", 5, opt, string),
            (M_TAGS, tags, "Tags", "tags", 6, opt, map_of_string),
        );
    };
}
pub(crate) use template_group_response;

/// An eventbridge rule template RESPONSE shape — the `Get`/`Create`/`Update` response,
/// which are member for member one shape (`smithy_query(query="shape",
/// shape="GetEventBridgeRuleTemplateResponse")`).
///
/// `CreatedAt` and `ModifiedAt` are the `date-time` members this is written out for.
macro_rules! event_bridge_rule_template_response {
    ($ty:ident, $schema_static:ident, $local:literal) => {
        $crate::service::date_time_wire::schema_and_serializer!(
            $ty,
            $schema_static,
            $local,
            (M_ARN, arn, "Arn", "arn", 0, opt, string),
            (M_CREATED_AT, created_at, "CreatedAt", "createdAt", 1, opt, date_time),
            (M_DESCRIPTION, description, "Description", "description", 2, opt, string),
            (
                M_EVENT_TARGETS, event_targets, "EventTargets", "eventTargets", 3, opt,
                list_of_struct(EventBridgeRuleTemplateTarget)
            ),
            (M_EVENT_TYPE, event_type, "EventType", "eventType", 4, opt, string),
            (M_GROUP_ID, group_id, "GroupId", "groupId", 5, opt, string),
            (M_ID, id, "Id", "id", 6, opt, string),
            (M_MODIFIED_AT, modified_at, "ModifiedAt", "modifiedAt", 7, opt, date_time),
            (M_NAME, name, "Name", "name", 8, opt, string),
            (M_TAGS, tags, "Tags", "tags", 9, opt, map_of_string),
        );
    };
}
pub(crate) use event_bridge_rule_template_response;

/// A cloudwatch alarm template RESPONSE shape — the `Get`/`Create`/`Update` response, which
/// are member for member one shape (`smithy_query(query="shape",
/// shape="GetCloudWatchAlarmTemplateResponse")`).
///
/// `CreatedAt` and `ModifiedAt` are the `date-time` members this is written out for.
macro_rules! cloud_watch_alarm_template_response {
    ($ty:ident, $schema_static:ident, $local:literal) => {
        $crate::service::date_time_wire::schema_and_serializer!(
            $ty,
            $schema_static,
            $local,
            (M_ARN, arn, "Arn", "arn", 0, opt, string),
            (
                M_COMPARISON_OPERATOR, comparison_operator, "ComparisonOperator",
                "comparisonOperator", 1, opt, string
            ),
            (M_CREATED_AT, created_at, "CreatedAt", "createdAt", 2, opt, date_time),
            (
                M_DATAPOINTS_TO_ALARM, datapoints_to_alarm, "DatapointsToAlarm",
                "datapointsToAlarm", 3, opt, integer
            ),
            (M_DESCRIPTION, description, "Description", "description", 4, opt, string),
            (
                M_EVALUATION_PERIODS, evaluation_periods, "EvaluationPeriods",
                "evaluationPeriods", 5, opt, integer
            ),
            (M_GROUP_ID, group_id, "GroupId", "groupId", 6, opt, string),
            (M_ID, id, "Id", "id", 7, opt, string),
            (M_METRIC_NAME, metric_name, "MetricName", "metricName", 8, opt, string),
            (M_MODIFIED_AT, modified_at, "ModifiedAt", "modifiedAt", 9, opt, date_time),
            (M_NAME, name, "Name", "name", 10, opt, string),
            (M_PERIOD, period, "Period", "period", 11, opt, integer),
            (M_STATISTIC, statistic, "Statistic", "statistic", 12, opt, string),
            (M_TAGS, tags, "Tags", "tags", 13, opt, map_of_string),
            (
                M_TARGET_RESOURCE_TYPE, target_resource_type, "TargetResourceType",
                "targetResourceType", 14, opt, string
            ),
            (M_THRESHOLD, threshold, "Threshold", "threshold", 15, opt, double),
            (
                M_TREAT_MISSING_DATA, treat_missing_data, "TreatMissingData",
                "treatMissingData", 16, opt, string
            ),
        );
    };
}
pub(crate) use cloud_watch_alarm_template_response;

/// A signal map RESPONSE shape — the `Create`/`Get`/`StartUpdate`/`StartMonitorDeployment`/
/// `StartDeleteMonitorDeployment` response, which are member for member one shape
/// (`smithy_query(query="shape",shape="GetSignalMapResponse")`).
///
/// `CreatedAt`, `LastDiscoveredAt` and `ModifiedAt` are the `date-time` members this is
/// written out for.
macro_rules! signal_map_response {
    ($ty:ident, $schema_static:ident, $local:literal) => {
        $crate::service::date_time_wire::schema_and_serializer!(
            $ty,
            $schema_static,
            $local,
            (M_ARN, arn, "Arn", "arn", 0, opt, string),
            (
                M_CLOUD_WATCH_ALARM_TEMPLATE_GROUP_IDS, cloud_watch_alarm_template_group_ids,
                "CloudWatchAlarmTemplateGroupIds", "cloudWatchAlarmTemplateGroupIds", 1, opt,
                list_of_string
            ),
            (M_CREATED_AT, created_at, "CreatedAt", "createdAt", 2, opt, date_time),
            (M_DESCRIPTION, description, "Description", "description", 3, opt, string),
            (
                M_DISCOVERY_ENTRY_POINT_ARN, discovery_entry_point_arn,
                "DiscoveryEntryPointArn", "discoveryEntryPointArn", 4, opt, string
            ),
            (M_ERROR_MESSAGE, error_message, "ErrorMessage", "errorMessage", 5, opt, string),
            (
                M_EVENT_BRIDGE_RULE_TEMPLATE_GROUP_IDS,
                event_bridge_rule_template_group_ids, "EventBridgeRuleTemplateGroupIds",
                "eventBridgeRuleTemplateGroupIds", 6, opt, list_of_string
            ),
            (
                M_FAILED_MEDIA_RESOURCE_MAP, failed_media_resource_map,
                "FailedMediaResourceMap", "failedMediaResourceMap", 7, opt,
                map_of_struct(MediaResource)
            ),
            (M_ID, id, "Id", "id", 8, opt, string),
            (
                M_LAST_DISCOVERED_AT, last_discovered_at, "LastDiscoveredAt",
                "lastDiscoveredAt", 9, opt, date_time
            ),
            (
                M_LAST_SUCCESSFUL_MONITOR_DEPLOYMENT, last_successful_monitor_deployment,
                "LastSuccessfulMonitorDeployment", "lastSuccessfulMonitorDeployment", 10, opt,
                struct_of(SuccessfulMonitorDeployment)
            ),
            (
                M_MEDIA_RESOURCE_MAP, media_resource_map, "MediaResourceMap",
                "mediaResourceMap", 11, opt, map_of_struct(MediaResource)
            ),
            (M_MODIFIED_AT, modified_at, "ModifiedAt", "modifiedAt", 12, opt, date_time),
            (
                M_MONITOR_CHANGES_PENDING_DEPLOYMENT, monitor_changes_pending_deployment,
                "MonitorChangesPendingDeployment", "monitorChangesPendingDeployment", 13, opt,
                boolean
            ),
            (
                M_MONITOR_DEPLOYMENT, monitor_deployment, "MonitorDeployment",
                "monitorDeployment", 14, opt, struct_of(MonitorDeployment)
            ),
            (M_NAME, name, "Name", "name", 15, opt, string),
            (M_STATUS, status, "Status", "status", 16, opt, string),
            (M_TAGS, tags, "Tags", "tags", 17, opt, map_of_string),
        );
    };
}
pub(crate) use signal_map_response;
