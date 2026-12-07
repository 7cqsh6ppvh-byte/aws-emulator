// SPDX-License-Identifier: CC0-1.0

//! Whether IAM lets the principal that SIGNED a request perform the action it asked for —
//! the decision taken in FRONT of every operation of this service, before anything is read
//! or written.
//!
//! Every operation of this API is signed with IAM credentials (`sigv4` is the only auth
//! scheme the model declares, `smithy_query(query="service_info")`), and a signed call is
//! decided by IAM ahead of the service: a caller whose identity-based policies do not allow
//! the action on the resource the request names is told it is not authorized, and the answer
//! says nothing about whether that stack exists here. That is what makes a MISSING GRANT
//! distinguishable from a missing stack: the first is IAM's own refusal, the second this
//! service's own `ValidationError`.
//!
//! The decision is taken per request, so a statement `iam:PutRolePolicy` wrote refuses the
//! next call and one `iam:DeleteRolePolicy` removed stops granting it — which is what makes a
//! least-privilege test, and a revocation drill, mean anything here. The most common caller
//! this bounds is a RUNNING function: a handler's own SDK calls are signed as the session of
//! its execution role, so what that role's documents say about `cloudformation:<operation>`
//! is what the handler is served or refused.
//!
//! Three pieces, each held in exactly one place:
//!
//! 1. **who it is, what it may do, and the decision** —
//!    [`crate::state::calling_principal`], the one place this service resolves the principal
//!    an access key id speaks for, reads the identity-based documents and the permissions
//!    boundary in force on it and asks [`::service_common::iam_authorization`] about an
//!    `(action, resource)` pair. The callers it does not bound — the account's own published
//!    credential, which every in-process call another emulated service makes presents, a
//!    principal carrying a grant this emulator cannot read, and an engine with no STS or IAM
//!    store — are named there;
//! 2. **what the request asks for** — the action and the resource, read off the request
//!    alone ([`action_for`], [`judged_resource`]), so a refused caller learns nothing about
//!    what the account holds;
//! 3. **where the decision is taken** — in the operation wrapper every request of this
//!    service passes through
//!    ([`super::query_error_envelope::RequestIdEnvelopeOperation`]), ahead of the handler.
//!    Wrapping is what makes it ONE decision: every modelled operation is judged by the same
//!    rule before its handler, so no handler can forget it and none of them takes it twice.
//!
//! ## The action and the resource
//!
//! CloudFormation publishes one IAM action per API operation, named by that operation
//! (`cloudformation:DescribeStacks`, `cloudformation:GetTemplate`), under the ARN namespace
//! this service signs with — so a statement scoped to `cloudformation:*` covers every
//! operation of it and nothing outside it.
//!
//! The resource is the STACK the request names, by the ARN CloudFormation gave that stack:
//! a stack id IS that ARN, and a stack name resolves to it through this service's own store
//! (`StackStore::resolve_any`, which keeps a deleted stack addressable). A name this Region
//! holds no stack for is judged against the ARN form a stack of that name would carry, with
//! the id wildcarded — the decision precedes the lookup, so it cannot depend on whether the
//! stack exists. A request that names no stack at all — a listing, a template validated, a
//! call about a stack set or about the extension registry — is judged against every resource
//! of this service in the account and the Region the request was signed for, written in this
//! service's own ARN form with the resource wildcarded rather than as a bare `*`, which is
//! what a statement has to cover to grant such a call.
//!
//! ## The ROLE a request hands over
//!
//! A request may also HAND CloudFormation a role to carry the work out as — the service role a
//! stack operation names (`RoleARN`), and the administration role a stack set names
//! (`AdministrationRoleARN`). "To pass a role (and its permissions) to an AWS service, a user
//! must have permissions to pass the role to the service" (IAM, "Granting a user permissions to
//! pass a role to an AWS service"), so such a request needs `iam:PassRole` on the role's OWN
//! ARN beside the operation's own action, and is refused in the same sentence and with the same
//! code when the documents in force do not allow it. That is what makes a grant scoped to one
//! role mean anything: a principal whose `iam:PassRole` names the one role it may delegate to
//! cannot hand the service any other, however broad its CloudFormation grant is.
//!
//! The decision is about the request that NAMES the role, not about the stack that holds one: a
//! later operation on a stack already carrying a service role names no role and is decided by
//! nothing here — "CloudFormation always uses this role for all future operations on the stack.
//! Provided that users have permission to operate on the stack, CloudFormation uses this role
//! even if the users don't have permission to pass it" (`CreateStackInput$RoleARN`). The
//! `iam:PassRole` a RESOURCE of a template earns is the other half of the same rule and is
//! [`crate::state::pass_role`]'s, decided per resource as that resource is created.
//!
//! ## The refusal
//!
//! No error shape of this model carries it — no operation of this service declares an access
//! error — because it belongs to the authorization layer ahead of the service rather than to
//! any one operation: it is answered with the wire error code CloudFormation publishes for an
//! unauthorized call ([`crate::state::service_role::ACCESS_DENIED`]) at HTTP 403, in this
//! service's own awsQuery envelope, so a client branches on the same code and reads the same
//! `<RequestId>` it reads on every other error of this endpoint.

use ::aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use ::aws_smithy_schema::serde::{SerdeError, SerializableStruct, ShapeSerializer};
use ::aws_smithy_schema::{Schema, ShapeId, ShapeType};
use ::smithy_server_runtime::{OperationContext, ServerHttpProtocol};

use crate::state::service_role::ACCESS_DENIED;

/// The HTTP status an authorization refusal carries — the status AWS answers an unauthorized
/// request with.
const ACCESS_DENIED_STATUS: u16 = 403;

/// The namespace this service's IAM actions are published under, which is also its SigV4
/// signing name and its ARN namespace ([`crate::state::ARN_NAMESPACE`]): a policy statement
/// spells one of them `cloudformation:<OperationName>`.
const ACTION_PREFIX: &str = crate::state::ARN_NAMESPACE;

/// The input member a request names the stack it is about in, which every operation of this
/// service that is about ONE stack binds under that name
/// (`smithy_query(query="operation")` for each of them: `StackName`, taking a stack name or a
/// stack id).
const STACK_MEMBER: &str = "StackName";

/// The input members a request HANDS CloudFormation a role to act as in — the members the
/// model targets at the `RoleARN` shape: `RoleARN` on the stack operations that name a service
/// role (`CreateStack`, `UpdateStack`, `DeleteStack`, `CreateChangeSet`, `RollbackStack`) and
/// `AdministrationRoleARN` on the stack-set ones (`CreateStackSet`, `UpdateStackSet`).
///
/// A request binding one of them is handing that role over, which is what needs
/// [`crate::state::pass_role::PASS_ROLE`] (see the module docs); every other operation binds
/// none and asks for nothing of the sort.
const HANDED_ROLE_MEMBERS: [&str; 2] = ["RoleARN", "AdministrationRoleARN"];

/// The IAM action an `operation` call performs: `cloudformation:<OperationName>`, the form
/// CloudFormation publishes its actions in.
#[must_use]
pub fn action_for(operation: &str) -> String {
    format!("{ACTION_PREFIX}:{operation}")
}

/// `Some(sentence)` when the documents in force on the calling principal do not let it
/// perform what this request asks for, and `None` when they do — including every caller the
/// gate does not bound (see the module docs).
///
/// TWO decisions, over the one principal this gate resolves: the operation's own action on the
/// resource the request names, and — for a request that HANDS CloudFormation a role to carry
/// the work out as ([`handed_role`]) — `iam:PassRole` on that role. The operation's own action
/// is decided first: a caller that may not make the call at all learns that rather than
/// learning something about the role it named.
///
/// Taken with NO store of this service locked, and before the request's own identifiers are
/// resolved: a refused request must read and write nothing.
#[must_use]
pub fn denial<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &OperationContext<'_>,
    req: &RtRequest,
    operation: &str,
) -> Option<String> {
    // Resolved ONCE, before anything of this service is locked, and asked both questions: the
    // two decisions are about the same principal and the same documents.
    let caller = crate::state::calling_principal::Caller::of(engine, ctx);
    let action = action_for(operation);
    let resource = judged_resource(engine, ctx, req);
    if let Some(message) = caller.unauthorized_message(&action, &resource) {
        return Some(message);
    }
    // "To pass a role (and its permissions) to an AWS service, a user must have permissions to
    // pass the role to the service" (IAM, "Granting a user permissions to pass a role to an AWS
    // service"): a request that names the role CloudFormation is to act as is handing that role
    // over, so it needs `iam:PassRole` on the role's OWN ARN — which is what makes a grant
    // scoped to one role cover the requests that hand over THAT role and no other. A request
    // that names none hands nothing over and is decided by nothing here, which is the position
    // a later operation on a stack that already holds a role is in: "CloudFormation always uses
    // this role for all future operations on the stack. Provided that users have permission to
    // operate on the stack, CloudFormation uses this role even if the users don't have
    // permission to pass it" (`CreateStackInput$RoleARN`).
    handed_role(req)
        .and_then(|role| caller.unauthorized_message(crate::state::pass_role::PASS_ROLE, &role))
}

/// The ARN of the role `req` hands CloudFormation to carry its work out as, or `None` when the
/// request hands over none.
///
/// A role is handed over by one of the members the model has for it ([`HANDED_ROLE_MEMBERS`])
/// carrying a value that IS a role ARN (`::service_common::arn::IAM_ROLE`, the workspace's one
/// reading of that form) — the same two halves [`crate::state::pass_role::passed_roles`] reads
/// a role out of a resource's properties by, so the request-level decision and the
/// resource-level one agree about what counts as handing a role over. An operation binds at
/// most one of those members, so at most one role is handed over per request.
fn handed_role(req: &RtRequest) -> Option<String> {
    HANDED_ROLE_MEMBERS
        .iter()
        .filter_map(|member| bound_parameter(req, member))
        .find(|value| ::service_common::arn::IAM_ROLE.admits(value))
}

/// The resource this request is judged against: the stack it names, by that stack's own ARN,
/// and otherwise every resource of this service in the account and Region (see the module
/// docs).
#[must_use]
pub fn judged_resource<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &OperationContext<'_>,
    req: &RtRequest,
) -> String {
    let region = crate::state::request_region(ctx.parts());
    let Some(named) = stack_named(req) else {
        return ::emulator_server::emulator_arn(crate::state::ARN_NAMESPACE, &region, "*");
    };
    // The stack's own ARN where this Region holds the stack the request named — a stack id is
    // that ARN already, and a name resolves to it — read and released before anything else
    // takes a lock.
    let held = crate::state::service_state(engine).and_then(|state| {
        state
            .lock()
            .resolve_any(&region, &named)
            .map(|stack| stack.stack_id.clone())
    });
    held.unwrap_or_else(|| {
        if named.starts_with("arn:") {
            return named;
        }
        // No stack of that name here: the ARN form one would carry, with the id a create
        // would mint wildcarded, because the decision precedes the lookup.
        ::emulator_server::emulator_arn(
            crate::state::ARN_NAMESPACE,
            &region,
            &format!("stack/{named}/*"),
        )
    })
}

/// The stack `req` names: the `StackName` parameter its awsQuery request binds, decoded as a
/// form value.
///
/// `None` when the request binds no stack, and when it binds one with no value — neither names
/// a stack, and an absent required member is the framework's own refusal, taken after this
/// gate.
fn stack_named(req: &RtRequest) -> Option<String> {
    bound_parameter(req, STACK_MEMBER)
}

/// The value `req` binds the input member `member` to, decoded as the form value it was
/// submitted as, or `None` when the request binds the member not at all or binds it empty.
///
/// An awsQuery client sends the operation's input as the parameters of a form-encoded body,
/// and a client that sends them in the query string of a `GET` addresses the same operation,
/// so both are read.
fn bound_parameter(req: &RtRequest, member: &str) -> Option<String> {
    let body = req
        .body()
        .bytes()
        .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
        .unwrap_or_default();
    let query = req.uri().split_once('?').map(|(_, query)| query);
    let found = [Some(body.as_str()), query]
        .into_iter()
        .flatten()
        .find_map(|form| ::service_common::query_parameter(form, member))
        .map(form_value)
        .filter(|value| !value.is_empty());
    found
}

/// One form parameter's value as it was submitted: `+` is a space and every escape is
/// decoded, which is how a client encodes a value — a stack id is an ARN, whose `:` and `/`
/// an SDK percent-encodes.
fn form_value(value: &str) -> String {
    let spaced = value.replace('+', " ");
    ::percent_encoding::percent_decode_str(&spaced)
        .decode_utf8_lossy()
        .into_owned()
}

/// The wire answer to a request this gate refused: the code CloudFormation publishes for an
/// unauthorized call at its 403, serialized through the SAME protocol a handler-returned
/// error goes through, so the refusal carries the envelope every other error of this service
/// does — and the `<RequestId>` the wrapper around this one adds to it.
///
/// An authorization decision never degrades into success, so this answers a response in every
/// case: where the error cannot be serialized through its schema, the same status, code and
/// message are written directly rather than letting the request reach a handler the gate
/// decided not to serve.
#[must_use]
pub fn refusal_response(protocol: &dyn ServerHttpProtocol, message: &str) -> RtResponse {
    let refused = AccessDenied {
        message: message.to_string(),
    };
    protocol
        .serialize_error(
            &refused,
            &ACCESS_DENIED_SCHEMA,
            ACCESS_DENIED,
            ACCESS_DENIED_STATUS,
        )
        .unwrap_or_else(|_| {
            let body = format!(
                "<ErrorResponse><Error><Type>Sender</Type><Code>{ACCESS_DENIED}</Code>\
                 <Message>{}</Message></Error></ErrorResponse>",
                xml_text(&refused.message)
            );
            let mut response = RtResponse::new(
                ::aws_smithy_runtime_api::http::StatusCode::try_from(ACCESS_DENIED_STATUS)
                    .expect("the status is a constant of this module"),
                ::aws_smithy_types::body::SdkBody::from(body),
            );
            response.headers_mut().insert("content-type", "text/xml");
            response
        })
}

/// `text` as the character data of an XML element: the five markup characters escaped, so a
/// sentence carrying one cannot change the document's structure.
fn xml_text(text: &str) -> String {
    text.chars()
        .map(|character| match character {
            '&' => "&amp;".to_string(),
            '<' => "&lt;".to_string(),
            '>' => "&gt;".to_string(),
            '"' => "&quot;".to_string(),
            '\'' => "&apos;".to_string(),
            held => held.to_string(),
        })
        .collect()
}

/// The `message` member of the synthetic error shape an authorization refusal is rendered
/// through.
static ACCESS_DENIED_MESSAGE: Schema = Schema::new_member(
    ShapeId::from_static(
        "smithy.framework#AccessDenied$message",
        "smithy.framework",
        "message",
    ),
    ShapeType::String,
    "message",
    0,
)
.with_xml_name("Message");

/// Schema for that shape.
///
/// Deliberately in the `smithy.framework` namespace, as the scaffold channel's own synthetic
/// shapes are: the shape is in no service's model — the refusal is IAM's, taken ahead of this
/// service — so it must not collide with a modelled one. The `<Code>` on the wire is the one
/// [`refusal_response`] names, not this shape's.
static ACCESS_DENIED_SCHEMA: Schema = Schema::new_struct(
    ShapeId::from_static(
        "smithy.framework#AccessDenied",
        "smithy.framework",
        "AccessDenied",
    ),
    ShapeType::Structure,
    &[&ACCESS_DENIED_MESSAGE],
);

/// The payload of that refusal: the one sentence IAM words an authorization failure in.
#[derive(Debug, Clone)]
struct AccessDenied {
    message: String,
}

impl SerializableStruct for AccessDenied {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        s.write_string(&ACCESS_DENIED_MESSAGE, self.message.as_str())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{action_for, form_value, handed_role, stack_named, HANDED_ROLE_MEMBERS, STACK_MEMBER};

    /// One awsQuery request carrying `form` as its body.
    fn request(form: &str) -> ::aws_smithy_runtime_api::http::Request {
        let mut req = ::aws_smithy_runtime_api::http::Request::new(
            ::aws_smithy_types::body::SdkBody::from(form.to_string()),
        );
        req.set_uri("https://cloudformation.us-east-1.amazonaws.com/")
            .expect("the test URI is well formed");
        req
    }

    /// RULE: the IAM action a request asks for is this service's namespace and the
    /// operation's own name, so a statement naming one covers exactly that operation.
    #[test]
    fn the_action_is_the_operations_own_name() {
        for (case, operation, expected) in [
            ("a read", "DescribeStacks", "cloudformation:DescribeStacks"),
            ("a template read", "GetTemplate", "cloudformation:GetTemplate"),
            ("a write", "CreateStack", "cloudformation:CreateStack"),
        ] {
            let action = action_for(operation);
            assert_eq!(
                action, expected,
                "case {case:?}: expected {expected:?}, got {action:?}"
            );
        }
    }

    /// RULE: the stack a request names is the `StackName` parameter it binds, decoded as the
    /// form value it was submitted as; a request binding none names none.
    ///
    /// The rows differ along the FORM the parameter arrives in: a plain name, a name among
    /// other parameters, a stack id whose ARN separators are escaped, a value carrying `+`, a
    /// request binding the member empty, and one binding no stack at all.
    #[test]
    fn the_stack_named_is_the_bound_parameter() {
        let rows: &[(&str, &str, Option<&str>)] = &[
            (
                "the one parameter",
                "Action=DescribeStacks&Version=2010-05-15&StackName=app",
                Some("app"),
            ),
            (
                "among other parameters",
                "Action=ListStackResources&StackName=app&NextToken=abc",
                Some("app"),
            ),
            (
                "a stack id, its ARN separators escaped",
                "Action=DescribeStacks&StackName=arn%3Aaws%3Acloudformation%3Aus-east-1%3A\
                 000000000000%3Astack%2Fapp%2F0123",
                Some("arn:aws:cloudformation:us-east-1:000000000000:stack/app/0123"),
            ),
            (
                "a value carrying a space as +",
                "Action=DescribeStacks&StackName=two+words",
                Some("two words"),
            ),
            ("no stack at all", "Action=ListStacks&Version=2010-05-15", None),
            ("the member bound empty", "Action=DescribeStacks&StackName=", None),
        ];
        for (case, form, expected) in rows {
            let named = stack_named(&request(form));
            assert_eq!(
                named.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {named:?}"
            );
        }
        assert_eq!(
            STACK_MEMBER, "StackName",
            "the member read is the one the model binds a stack under"
        );
        assert_eq!(
            form_value("a%2Bb"),
            "a+b",
            "case \"an escaped plus\": expected the submitted value"
        );
    }

    /// RULE: the role a request hands CloudFormation to act as is one of the members the model
    /// has for it, carrying a value that IS a role ARN; a request binding neither, or binding
    /// one with something that is not a role's ARN, hands no role over.
    ///
    /// The rows differ along WHICH member carries it (a stack operation's service role, a stack
    /// set's administration role), the FORM the value arrives in (escaped ARN separators), and
    /// the ways a request names no role at all (no member, an empty member, a value of another
    /// resource type, and a stack name that merely looks like one).
    #[test]
    fn the_role_handed_over_is_a_role_arn_bound_to_a_role_member() {
        let role = "arn:aws:iam::000000000000:role/deploy";
        let escaped = "arn%3Aaws%3Aiam%3A%3A000000000000%3Arole%2Fdeploy";
        let rows: &[(&str, String, Option<&str>)] = &[
            (
                "a stack create naming its service role",
                format!("Action=CreateStack&StackName=app&RoleARN={escaped}"),
                Some(role),
            ),
            (
                "a stack delete naming the same role",
                format!("Action=DeleteStack&StackName=app&RoleARN={escaped}"),
                Some(role),
            ),
            (
                "a stack set naming its administration role",
                format!("Action=CreateStackSet&StackSetName=set&AdministrationRoleARN={escaped}"),
                Some(role),
            ),
            (
                "a create naming no role",
                "Action=CreateStack&StackName=app&TemplateBody=%7B%7D".to_string(),
                None,
            ),
            (
                "the member bound empty",
                "Action=CreateStack&StackName=app&RoleARN=".to_string(),
                None,
            ),
            (
                "a member carrying the ARN of another resource type",
                "Action=CreateStack&StackName=app&RoleARN=arn%3Aaws%3Aiam%3A%3A000000000000%3A\
                 user%2Fdeploy"
                    .to_string(),
                None,
            ),
            (
                "a stack id that is an ARN, bound to the stack member",
                "Action=DescribeStacks&StackName=arn%3Aaws%3Acloudformation%3Aus-east-1%3A\
                 000000000000%3Astack%2Fapp%2F0123"
                    .to_string(),
                None,
            ),
        ];
        for (case, form, expected) in rows {
            let handed = handed_role(&request(form));
            assert_eq!(
                handed.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {handed:?}"
            );
        }
        assert_eq!(
            HANDED_ROLE_MEMBERS,
            ["RoleARN", "AdministrationRoleARN"],
            "the members read are the ones the model targets at its role-ARN shape"
        );
    }
}
