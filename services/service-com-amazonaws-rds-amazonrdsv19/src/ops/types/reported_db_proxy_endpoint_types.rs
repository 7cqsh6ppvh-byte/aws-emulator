// SPDX-License-Identifier: CC0-1.0

//! The one type every REPORT of a DB proxy endpoint answers an endpoint through: the modelled
//! `DBProxyEndpoint` and the `EndpointType` beside it.
//!
//! HAND-WRITTEN, not rendered from the model: this module exists because the member it adds is
//! not in the model at all, so a model refresh must not be able to drop it. It lives in its own
//! file rather than in `shared_types`, which the next refresh rewrites.
//!
//! RECORDED behaviour, not modelled: `DBProxyEndpoint` as this model declares it carries no
//! `EndpointType` member
//! (`smithy_query(query="shape",shape="DBProxyEndpoint",model_path="services/service-com-amazonaws-rds-amazonrdsv19/smithy-model/com-amazonaws-rds-amazonrdsv19.json")`),
//! while Amazon RDS reports one on every endpoint it answers with — the member that says whether
//! the endpoint is one a caller created or the one RDS created with the proxy, which is the
//! distinction `DBProxyEndpoint$IsDefault` carries as a flag.
//! `#[smithy_macros::smithy(shape = …)]` derives a structure's schema and codecs from the model's
//! member list and admits exactly that list, so a member the model omits cannot be declared
//! through the derive: it is written by [`ReportedDBProxyEndpoint`] instead. The model's own
//! members keep the indices the derive gives them, so a later model refresh that declares
//! `EndpointType` only has to move the member onto `DBProxyEndpoint` and this wrapper disappears.

use super::*;

/// The `EndpointType` member of a DB proxy endpoint, appended AFTER the member list the model
/// declares for `DBProxyEndpoint` (which occupies indices 0..=11).
const M_ENDPOINT_TYPE: ::aws_smithy_schema::Schema = ::aws_smithy_schema::Schema::new_member(
    ::aws_smithy_schema::ShapeId::from_static(
        "com.amazonaws.rds#DBProxyEndpoint$EndpointType",
        "com.amazonaws.rds",
        "EndpointType",
    ),
    ::aws_smithy_schema::ShapeType::String,
    "EndpointType",
    12,
);

/// One DB proxy endpoint as a report of it answers it: the modelled [`DBProxyEndpoint`] and the
/// `EndpointType` beside it ([`M_ENDPOINT_TYPE`]).
#[derive(Debug, Clone, Default)]
pub struct ReportedDBProxyEndpoint {
    /// The endpoint, as the model declares it.
    pub endpoint: DBProxyEndpoint,
    /// Which KIND of endpoint of its proxy this is — the value
    /// [`crate::state::proxy_endpoint_type`] computes from `IsDefault`, absent only where no
    /// endpoint is being reported at all.
    pub endpoint_type: Option<String>,
}

impl ReportedDBProxyEndpoint {
    /// The schema of the endpoint this type reports, which is the MODEL's own `DBProxyEndpoint`
    /// schema: the member beside it is written through [`M_ENDPOINT_TYPE`], so the shape
    /// identity, and with it the name every protocol gives the element, stays the modelled one.
    pub const SCHEMA: ::aws_smithy_schema::Schema = DBProxyEndpoint::SCHEMA;
}

impl ::aws_smithy_schema::serde::SerializableStruct for ReportedDBProxyEndpoint {
    fn serialize_members(
        &self,
        serializer: &mut dyn ::aws_smithy_schema::serde::ShapeSerializer,
    ) -> ::std::result::Result<(), ::aws_smithy_schema::serde::SerdeError> {
        ::aws_smithy_schema::serde::SerializableStruct::serialize_members(
            &self.endpoint,
            serializer,
        )?;
        if let Some(endpoint_type) = self.endpoint_type.as_deref() {
            serializer.write_string(&M_ENDPOINT_TYPE, endpoint_type)?;
        }
        Ok(())
    }
}

impl ::aws_smithy_schema_server::DeserializableStruct for ReportedDBProxyEndpoint {
    /// Reads the modelled endpoint and nothing else: `EndpointType` is a member only a RESPONSE
    /// carries, so a value read off the wire has none to report.
    fn deserialize(
        deserializer: &mut dyn ::aws_smithy_schema::serde::ShapeDeserializer,
    ) -> ::std::result::Result<Self, ::aws_smithy_schema::serde::SerdeError> {
        Ok(Self {
            endpoint:
                <DBProxyEndpoint as ::aws_smithy_schema_server::DeserializableStruct>::deserialize(
                    deserializer,
                )?,
            endpoint_type: None,
        })
    }
}
