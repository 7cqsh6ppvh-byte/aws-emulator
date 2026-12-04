// SPDX-License-Identifier: CC0-1.0

//! The whole NUMBERS this front door reads a request's integer members out of: each one taken
//! at the nearest value the member's modelled integral type can represent, in the direction
//! the model declares no bound in.
//!
//! # The rule
//!
//! A member whose `@range` leaves a direction unbounded admits every value in that direction,
//! so a number the request carries past what the member's modelled integral type can hold is
//! read AT that type's limit rather than refused. A group's `Precedence` is such a member —
//! "a non-negative integer value", `PrecedenceType` an integer with `@range` min 0 and no
//! maximum (`smithy_query(query="shape",shape="PrecedenceType")`) — and Amazon Cognito is
//! recorded answering an update that asks for a precedence above the signed 32-bit range 200,
//! with the group carrying the largest precedence that range holds. The model's own bounds are
//! untouched: a value past a maximum the model DOES declare, and one under a declared minimum,
//! are left exactly as the request wrote them, so the constraint walk still refuses them and
//! still quotes the value the caller sent.
//!
//! # Scope
//!
//! The numbers re-read are the body object's own, which is where the codec binds a member to
//! the integral type it was declared with; the type of a position INSIDE a member is not
//! resolvable from the input schema at all (a member schema carries its own name and kind
//! rather than the shape it targets), so a number at a deeper position keeps the framework's
//! own reading. Every integral width the model declares is read against its own limits, so
//! an operation or a member added later needs nothing here.
//!
//! # Why a seam and not a line in each handler
//!
//! The width decides whether the member ever BECOMES a value: the framework's codec reads a
//! body number into the Rust integer the member is generated as and refuses the whole request
//! when the number does not fit, before any handler runs and before the constraint walk can
//! state a violation about any member. No handler can see that; the only place the decision is
//! still open is the request, which is why the rule lives in a wrapper around each modelled
//! operation ([`WithRepresentableIntegers`]) that re-reads the body it is handed and then runs
//! the operation unchanged. Deserialization, constraint validation, the handler and every
//! response stay the framework's and this service's own.

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use ::aws_smithy_schema::{Schema, ShapeType};
use ::aws_smithy_schema_server::constraints::RangeTrait;
use ::aws_smithy_types::body::SdkBody;
use ::serde_json::Value;
use ::smithy_server_runtime::{BoxFuture, ErasedOperation, OperationContext, Service};

/// One modelled operation, served with every integer of its body read at a value the member's
/// modelled type can carry.
///
/// Holds the operation's input schema beside the operation, rather than reading it off an
/// [`::smithy_server_runtime::Operation`] bound: this wrapper sits OUTSIDE the layer that
/// collects a refusal's submitted values ([`super::WithSubmittedValues`]), which is erased, so
/// the body that layer reads is the one this rule already decided.
pub struct WithRepresentableIntegers {
    /// The schema of the wrapped operation's input, which is what says how wide each member
    /// the body names is and what bounds the model declares on it.
    input_schema: &'static Schema,
    /// The operation this one wraps, served for every request, re-read or not.
    operation: Box<dyn ErasedOperation>,
}

impl WithRepresentableIntegers {
    /// Serve `operation`, whose input is `input_schema`, under this rule.
    pub fn new(input_schema: &'static Schema, operation: Box<dyn ErasedOperation>) -> Self {
        Self {
            input_schema,
            operation,
        }
    }
}

impl ErasedOperation for WithRepresentableIntegers {
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            match with_representable_integers(req, self.input_schema) {
                Some(reread) => self.operation.run(svc, &reread, ctx).await,
                None => self.operation.run(svc, req, ctx).await,
            }
        })
    }

    /// The wrapped operation's modelled auth schemes: how a request's numbers are read cannot
    /// change which schemes sign it.
    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        self.operation.auth_schemes()
    }
}

/// `req` with every top-level body number that names an integral member of `input_schema`,
/// and sits past what that member's type can represent in a direction the model bounds
/// nowhere, replaced by the limit of that type — or `None` when there is nothing to re-read.
///
/// `None` covers every request the codec already reads: an empty body, a body that is not a
/// JSON object, an operation whose input declares no integral member, and a body whose
/// numbers all fit the members they were written under.
fn with_representable_integers(req: &RtRequest, input_schema: &Schema) -> Option<RtRequest> {
    let bytes = req.body().bytes()?;
    if bytes.is_empty() {
        return None;
    }
    let Ok(Value::Object(mut object)) = ::serde_json::from_slice::<Value>(bytes) else {
        return None;
    };
    let mut reread = false;
    for member in input_schema.members().iter().copied() {
        let Some(limits) = representable_limits(member) else {
            continue;
        };
        let Some(key) = body_key(member) else {
            continue;
        };
        let Some(carried) = object.get(key).and_then(whole_number) else {
            continue;
        };
        let Some(read_at) = limits.read_at(carried, declared_range(member)) else {
            continue;
        };
        object.insert(key.to_string(), Value::from(read_at));
        reread = true;
    }
    if !reread {
        return None;
    }

    let body = ::serde_json::to_vec(&Value::Object(object)).ok()?;
    let length = body.len().to_string();
    let mut out = RtRequest::new(SdkBody::from(body));
    out.set_uri(req.uri()).ok()?;
    out.set_method(req.method()).ok()?;
    for (name, value) in req.headers().iter() {
        // `append`, not `insert`: a repeated or multi-valued header must keep every value,
        // exactly as the router's own request rebuild does.
        out.headers_mut().append(name.to_string(), value.to_string());
    }
    // The re-read body is a different number of bytes, so a request that declared its length
    // declares the new one. A decimal length is always a valid header value; a value the HTTP
    // layer refused would leave a length describing the body that is no longer there, so the
    // header is REMOVED in that case.
    if out.headers().get("content-length").is_some()
        && out
            .headers_mut()
            .try_insert("content-length", length)
            .is_err()
    {
        out.headers_mut().remove("content-length");
    }
    Some(out)
}

/// The values one modelled integral type can represent, inclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RepresentableLimits {
    least: i64,
    greatest: i64,
}

impl RepresentableLimits {
    /// The value `carried` is read at, or `None` when the member's own type and the model's
    /// own bounds already admit it as written.
    ///
    /// A number past what the type can represent is read at that limit only while the model
    /// declares no bound of its own in that direction: where it does, the value belongs to the
    /// bound it breaks and is left as written, so the constraint walk refuses it and quotes
    /// the value the request carried.
    fn read_at(&self, carried: i128, declared: Option<RangeTrait>) -> Option<i64> {
        let declared_maximum = declared.and_then(|range| range.max);
        let declared_minimum = declared.and_then(|range| range.min);
        if carried > i128::from(self.greatest) && declared_maximum.is_none() {
            return Some(self.greatest);
        }
        if carried < i128::from(self.least) && declared_minimum.is_none() {
            return Some(self.least);
        }
        None
    }
}

/// What `member`'s modelled type can represent, or `None` for a member the model does not
/// declare as an integer of a fixed width.
///
/// Each width is the Smithy integral type's own
/// (<https://smithy.io/2.0/spec/simple-types.html>), which is the width the generated input
/// reads that member into and therefore the one a body number has to fit.
fn representable_limits(member: &Schema) -> Option<RepresentableLimits> {
    let (least, greatest) = match member.shape_type() {
        ShapeType::Byte => (i64::from(i8::MIN), i64::from(i8::MAX)),
        ShapeType::Short => (i64::from(i16::MIN), i64::from(i16::MAX)),
        ShapeType::Integer => (i64::from(i32::MIN), i64::from(i32::MAX)),
        ShapeType::Long => (i64::MIN, i64::MAX),
        _ => return None,
    };
    Some(RepresentableLimits { least, greatest })
}

/// The `@range` the model declares on `member`, or `None` where it declares none — in which
/// case the member is bounded in neither direction.
fn declared_range(member: &Schema) -> Option<RangeTrait> {
    member
        .traits()?
        .get(&RangeTrait::TRAIT_ID)?
        .as_any()
        .downcast_ref::<RangeTrait>()
        .copied()
}

/// The body key the codec binds `member` under: the wire name the model gives it, or its own
/// member name where the model renames nothing.
fn body_key(member: &Schema) -> Option<&str> {
    member
        .json_name()
        .map(|renamed| renamed.value())
        .or_else(|| member.member_name())
}

/// `value` as the whole number it carries, or `None` for everything that is not one: a
/// fraction, text, a boolean, a collection, an absent member. A number too large for any
/// integral type still reads as one — it is exactly the value this rule is about — so the
/// widest integral type here is `i128` and a number no integer can hold at all is read at
/// `i128`'s own limit, which is past every limit above.
fn whole_number(value: &Value) -> Option<i128> {
    let number = value.as_number()?;
    if let Some(signed) = number.as_i64() {
        return Some(i128::from(signed));
    }
    if let Some(unsigned) = number.as_u64() {
        return Some(i128::from(unsigned));
    }
    let floating = number.as_f64()?;
    (floating.fract() == 0.0).then_some(floating as i128)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One `Precedence`-shaped member: an integer whose `@range` states a minimum and no
    /// maximum, which is the member class this rule is about.
    static PRECEDENCE: Schema = Schema::new_member(
        ::aws_smithy_schema::ShapeId::from_static(
            "com.amazonaws.cognitoidentityprovider#UpdateGroupRequest$Precedence",
            "com.amazonaws.cognitoidentityprovider",
            "Precedence",
        ),
        ShapeType::Integer,
        "Precedence",
        0,
    );

    /// The limits of the three fixed widths this model's integral members are declared in,
    /// read off the schema rather than stated here.
    #[test]
    fn each_integral_width_reports_its_own_limits() {
        let limits = representable_limits(&PRECEDENCE).expect("an integer member has limits");
        assert_eq!(
            limits,
            RepresentableLimits {
                least: i64::from(i32::MIN),
                greatest: i64::from(i32::MAX),
            },
            "case \"an integer member\": expected the signed 32-bit range, got {limits:?}"
        );
    }

    /// A number past the width is read at the width's limit only where the model declares no
    /// bound in that direction.
    #[test]
    fn a_number_past_the_width_is_read_at_the_limit_the_model_leaves_unbounded() {
        let limits = RepresentableLimits {
            least: i64::from(i32::MIN),
            greatest: i64::from(i32::MAX),
        };
        let unbounded_above = Some(RangeTrait::new(Some(0.0), None));
        let bounded_above = Some(RangeTrait::new(Some(1.0), Some(60.0)));
        let cases: &[(&str, i128, Option<RangeTrait>, Option<i64>)] = &[
            (
                "one past the greatest, with no declared maximum",
                i128::from(i32::MAX) + 1,
                unbounded_above,
                Some(i64::from(i32::MAX)),
            ),
            (
                "the greatest itself",
                i128::from(i32::MAX),
                unbounded_above,
                None,
            ),
            (
                "far past the greatest, with no declared maximum",
                i128::from(u64::MAX),
                unbounded_above,
                Some(i64::from(i32::MAX)),
            ),
            (
                "one past the greatest, with a declared maximum",
                i128::from(i32::MAX) + 1,
                bounded_above,
                None,
            ),
            (
                "one under the least, with a declared minimum",
                i128::from(i32::MIN) - 1,
                unbounded_above,
                None,
            ),
            (
                "one under the least, with no declared bounds at all",
                i128::from(i32::MIN) - 1,
                None,
                Some(i64::from(i32::MIN)),
            ),
            ("zero", 0, None, None),
        ];
        for (case, carried, declared, expected) in cases {
            let read_at = limits.read_at(*carried, *declared);
            assert_eq!(
                read_at, *expected,
                "case {case:?}: expected {expected:?}, got {read_at:?}"
            );
        }
    }

    /// Only a WHOLE number is a candidate: everything else keeps the framework's reading.
    #[test]
    fn only_a_whole_number_is_read() {
        let cases: &[(&str, Value, Option<i128>)] = &[
            ("a whole number", ::serde_json::json!(7), Some(7)),
            (
                "a number past every integral width",
                ::serde_json::json!(1.0e30_f64),
                Some(1.0e30_f64 as i128),
            ),
            ("a fraction", ::serde_json::json!(1.5), None),
            ("text", ::serde_json::json!("7"), None),
            ("a boolean", ::serde_json::json!(true), None),
            ("null", ::serde_json::json!(null), None),
            ("a list", ::serde_json::json!([7]), None),
        ];
        for (case, value, expected) in cases {
            let read = whole_number(value);
            assert_eq!(
                read, *expected,
                "case {case:?}: expected {expected:?}, got {read:?}"
            );
        }
    }
}
