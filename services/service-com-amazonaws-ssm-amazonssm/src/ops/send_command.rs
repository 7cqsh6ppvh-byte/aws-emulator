// SPDX-License-Identifier: CC0-1.0

//! @op SendCommand
//! Run a document on managed nodes — the write half of this service's Run Command slice.
//! This is the ONLY file to touch for this operation.
//!
//! What it persists is read back by `GetCommandInvocation`; both reach the one store in
//! [`crate::state::commands`].
//!
//! A send is a signed call, so it is decided against the CALLER's own identity-based IAM
//! policies first ([`crate::state::identity_authorization`]): the action is this operation's
//! own (`ssm:SendCommand`) and the resource is the EC2 instance ARN of each node the request
//! NAMES — the account's resources for one that names none and describes its nodes instead.
//! A caller no readable document allows is refused `AccessDeniedException` before anything is
//! resolved and before a command is minted, so the refusal does not depend on what the
//! account holds.
//!
//! The CONFIGURATION the request carries is read first, because it is a property of the
//! REQUEST rather than of anything the endpoint holds: the role notifications are published
//! with (`InvalidRole`) and the notification block itself (`InvalidNotificationConfig`,
//! which a block asking for notifications without naming the topic to publish them to is
//! refused with). So a send whose configuration cannot be served is refused for that
//! configuration whatever state the nodes it was addressed to are in.
//!
//! The send then resolves three things from state and refuses what
//! it cannot resolve, IN THIS ORDER — the document and the values it declares are decided
//! before any node is, so a parameter the document does not admit is what such a send is
//! refused for whatever state the nodes it was addressed to are in:
//!
//! * the DOCUMENT, by name or by its ARN, among the documents the Region holds and the
//!   ones Systems Manager publishes (`InvalidDocument`), at the version the request named
//!   (`InvalidDocumentVersion`), with the parameter values that document declares
//!   (`InvalidParameters`);
//! * the nodes the request NAMES in `InstanceIds`, which must each be a node registered in
//!   that Region and in a state that can take a command (`InvalidInstanceId`), named once
//!   (`DuplicateInstanceId`), and running a platform the document supports
//!   (`UnsupportedPlatformType`);
//! * the nodes the request DESCRIBES in `Targets`, which are search criteria rather than
//!   identities ([`crate::state::commands::nodes_matching_target`]): criteria that
//!   describe no registered node select none, and the command is sent with no invocation
//!   rather than refused — except for the two keys that NAME nodes rather than describing
//!   them (`InstanceIds`, `AWS::EC2::Instance`), whose values are node ids and are
//!   resolved like the ones `InstanceIds` carries
//!   ([`crate::state::commands::node_ids_a_target_names`]).
//!
//! The command is minted `Pending` with one `Pending` invocation per resolved node —
//! "the command hasn't been sent to any managed nodes" — and the counts the response
//! reports are counted from those invocations. What each invocation reports from the next
//! read on is what this send ACTUALLY DID for its node: a step the node's agent runs is in
//! flight on the node until the instant the clock owes it
//! (`commands::INVOCATION_COMPLETES_AFTER`), while the patch-baseline step is performed by
//! this service against its own compliance state and is therefore finished — and reported
//! finished — as soon as the send has performed it. A send whose criteria selected NO node
//! has no invocation to wait on at all, so the clock settles that command rather than
//! leaving it `Pending`
//! ([`crate::state::commands::CommandRecord::materialize_due`]).
//!
//! Two members are persisted and reported but not RESOLVED here. `OutputS3BucketName` is
//! a bucket of another service, which this crate holds no state of, so a send is not
//! refused `InvalidOutputFolder` for one the account may not hold; and `OutputS3Region` is
//! the member whose own documentation says "the system ignores it … Instead, Systems
//! Manager automatically determines the Amazon Web Services Region of the S3 bucket", so
//! nothing a request carries is stored for it and what the command REPORTS for it is the
//! Region it was sent to ([`crate::state::commands::CommandRecord::to_command`]).
//!
//! ## Shape of an operation
//!
//! Each operation is a struct that owns the shared engine and implements
//! [`smithy_server_runtime::Operation`]. The framework constructs one per service via
//! `SendCommand::new(engine)` and drives it through the centralized request walk:
//! deserialize → validate → `handle` → serialize. You write ONLY the `handle` body.
//!
//! ## Reaching this service's state
//!
//! The engine is held on `self` (constructor-injected), NOT passed per request — so
//! engine access is guaranteed by the time any request runs. Reach the store through
//! [`crate::state::service_state`] and read and write it through the guard it hands back:
//!
//! ```ignore
//!     let state = crate::state::service_state(&*self.engine)
//!         .ok_or(/* a modelled server error */)?;
//!     state.lock().your_field = /* ... */;
//! ```
//!
//! `ctx` ([`smithy_server_runtime::OperationContext`]) carries request metadata only —
//! headers, URI, method, and anything middleware placed in `ctx.parts().extensions`.
//! The engine is NOT reached through `ctx`.
//!
//! @generated by the emulator core scaffold op-stub generator.
//! Shared types live in `super::types`; the error channel in `crate::scaffolded`.
//!
//! ---
//!
//! # Modeled contract for `SendCommand`
//!
//! What AWS documents for this operation, from this service's Smithy model. HTML is
//! stripped and long entries are clipped at ` …`. For the FULL text of any one item,
//! ask the model rather than reading the raw JSON:
//!
//! ```text
//! smithy_query(query="doc",shape="<Shape>",member="<Member>",model_path="services/service-com-amazonaws-ssm-amazonssm/smithy-model/com-amazonaws-ssm-amazonssm.json")
//! ```
//!
//! Runs commands on one or more managed nodes.
//!
//! ## Input
//!
//! * `AlarmConfiguration` (AlarmConfiguration) — The CloudWatch alarm you want to apply to
//!   your command.
//! * `CloudWatchOutputConfig` (CloudWatchOutputConfig) — Enables Amazon Web Services Systems
//!   Manager to send Run Command output to Amazon CloudWatch Logs. Run Command is a tool in
//!   Amazon Web Services Systems Manager.
//! * `Comment` (Comment, len 0..100) — User-specified information about the command, such as
//!   a brief description of what the command should do.
//! * `DocumentHash` (DocumentHash, len 0..256) — The Sha256 or Sha1 hash created by the
//!   system when the document was created. Sha1 hashes have been deprecated.
//! * `DocumentHashType` (DocumentHashType, one of: Sha1 | Sha256) — Sha256 or Sha1. Sha1
//!   hashes have been deprecated.
//! * `DocumentName` (DocumentARN, pattern ^[a-zA-Z0-9_\-.:/]{3,128}$) **required** — The name
//!   of the Amazon Web Services Systems Manager document (SSM document) to run. This can be a
//!   public document or a custom document. To run a shared document belonging to another
//!   account, specify the document Amazon Resource Name (ARN). For more information about how
//!   to use shared documents, see Sharing SSM documents in the Amazon Web Services Systems
//!   Manager User Guide. If you specify a document name or ARN that hasn't been shared with
//!   your account, you receive an InvalidDocument error.
//! * `DocumentVersion` (DocumentVersion, pattern ^([$]LATEST|[$]DEFAULT|^[1-9][0-9]*$)$) —
//!   The SSM document version to use in the request. You can specify $DEFAULT, $LATEST, or a
//!   specific version number. If you run commands by using the Command Line Interface (Amazon
//!   Web Services CLI), then you must escape the first two options by using a backslash. If
//!   you specify a version number, then you don't need to use the backslash. For example:
//!   --document-version "\$DEFAULT" --document-version "\$LATEST" --document-version "3"
//! * `InstanceIds` (InstanceIdList, len 0..50) — The IDs of the managed nodes where the
//!   command should run. Specifying managed node IDs is most useful when you are targeting a
//!   limited number of managed nodes, though you can specify up to 50 IDs. To target a larger
//!   number of managed nodes, or if you prefer not to list individual node IDs, we recommend
//!   using the Targets option instead. Using Targets, which accepts tag key-value pairs to
//!   identify the managed nodes to send commands to, you can a send command to tens,
//!   hundreds, or thousands of nodes at once. For more information about how to use targets,
//!   see Run commands at scale in the Amazon Web Services Systems Manager User Guide.
//! * `MaxConcurrency` (MaxConcurrency, len 1..7, pattern
//!   ^([1-9][0-9]*|[1-9][0-9]%|[1-9]%|100%)$) — (Optional) The maximum number of managed
//!   nodes that are allowed to run the command at the same time. You can specify a number
//!   such as 10 or a percentage such as 10%. The default value is 50. For more information
//!   about how to use MaxConcurrency, see Using concurrency controls in the Amazon Web
//!   Services Systems Manager User Guide.
//! * `MaxErrors` (MaxErrors, len 1..7, pattern ^([1-9][0-9]*|[0]|[1-9][0-9]%|[0-9]%|100%)$) —
//!   The maximum number of errors allowed without the command failing. When the command fails
//!   one more time beyond the value of MaxErrors, the systems stops sending the command to
//!   additional targets. You can specify a number like 10 or a percentage like 10%. The
//!   default value is 0. For more information about how to use MaxErrors, see Using error
//!   controls in the Amazon Web Services Systems Manager User Guide.
//! * `NotificationConfig` (NotificationConfig) — Configurations for sending notifications.
//! * `OutputS3BucketName` (S3BucketName, len 3..63) — The name of the S3 bucket where command
//!   execution responses should be stored.
//! * `OutputS3KeyPrefix` (S3KeyPrefix, len 0..500) — The directory structure within the S3
//!   bucket where the responses should be stored.
//! * `OutputS3Region` (S3Region, len 3..20) — (Deprecated) You can no longer specify this
//!   parameter. The system ignores it. Instead, Systems Manager automatically determines the
//!   Amazon Web Services Region of the S3 bucket.
//! * `Parameters` (Parameters) — The required and optional parameters specified in the
//!   document being run.
//! * `ServiceRoleArn` (ServiceRole) — The ARN of the Identity and Access Management (IAM)
//!   service role to use to publish Amazon Simple Notification Service (Amazon SNS)
//!   notifications for Run Command commands. This role must provide the sns:Publish
//!   permission for your notification topic. For information about creating and using this
//!   service role, see Monitoring Systems Manager status changes using Amazon SNS
//!   notifications in the Amazon Web Services Systems Manager User Guide.
//! * `Targets` (Targets, len 0..5) — An array of search criteria that targets managed nodes
//!   using a Key,Value combination that you specify. Specifying targets is most useful when
//!   you want to send a command to a large number of managed nodes at once. Using Targets,
//!   which accepts tag key-value pairs to identify managed nodes, you can send a command to
//!   tens, hundreds, or thousands of nodes at once. To send a command to a smaller number of
//!   managed nodes, you can use the InstanceIds option instead. For more information about
//!   how to use targets, see Run commands at scale in the Amazon Web Services Systems Manager
//!   User Guide.
//! * `TimeoutSeconds` (TimeoutSeconds, range 30..2592000) — If this time is reached and the
//!   command hasn't already started running, it won't run.
//!
//! ## Output
//!
//! * `Command` (Command) — The request as it was received by Systems Manager. Also provides
//!   the command ID which can be used future references to this request.
//!
//! ## Errors
//!
//! * `AccessDeniedException` (HTTP 400) — widened in through `extra_errors` (see below): the
//!   requester doesn't have permissions to perform the requested operation.
//! * `DuplicateInstanceId` (HTTP 400) — You can't specify a managed node ID in more than one
//!   association.
//! * `InternalServerError` (HTTP 500) — An error occurred on the server side.
//! * `InvalidDocument` (HTTP 400) — The specified SSM document doesn't exist.
//! * `InvalidDocumentVersion` (HTTP 400) — The document version isn't valid or doesn't exist.
//! * `InvalidInstanceId` (HTTP 400) — The following problems can cause this exception: You
//!   don't have permission to access the managed node. Amazon Web Services Systems Manager
//!   Agent (SSM Agent) isn't running. Verify that SSM Agent is running. SSM Agent isn't
//!   registered with the SSM endpoint. Try reinstalling SSM Agent. The managed node isn't in
//!   a valid state. Valid states are: Running, Pending, Stopped, and Stopping. Invalid states
//!   are: Shutting-down and Terminated.
//! * `InvalidNotificationConfig` (HTTP 400) — One or more configuration items isn't valid.
//!   Verify that a valid Amazon Resource Name (ARN) was provided for an Amazon Simple
//!   Notification Service topic.
//! * `InvalidOutputFolder` (HTTP 400) — The S3 bucket doesn't exist.
//! * `InvalidParameters` (HTTP 400) — You must specify values for all required parameters in
//!   the Amazon Web Services Systems Manager document (SSM document). You can only supply
//!   values to parameters defined in the SSM document.
//! * `InvalidRole` (HTTP 400) — The role name can't contain invalid characters. Also verify
//!   that you specified an IAM role for notifications that includes the required trust
//!   policy. For information about configuring the IAM role for Run Command notifications,
//!   see Monitoring Systems Manager status changes using Amazon SNS notifications in the
//!   Amazon Web Services Systems Manager User Guide.
//! * `MaxDocumentSizeExceeded` (HTTP 400) — The size limit of a document is 64 KB.
//! * `UnsupportedPlatformType` (HTTP 400) — The document doesn't support the platform type of
//!   the given managed node IDs. For example, you sent an document for a Windows managed node
//!   to a Linux node.

#[allow(unused_imports)]
use super::types::*;

// `#[operation_error]` below expands to an invocation of the LOCAL declarative
// `smithy!` macro, which this line is what emits into the module. Without it the
// expansion fails with `cannot find macro 'smithy' in this scope` and the
// `SendCommandError` enum is never produced.
smithy_macros::smithy_model!("smithy-model/com-amazonaws-ssm-amazonssm.json");

// The operation's MODELED errors. `#[operation_error]` accepts only variants the
// model declares for this operation, so the scaffold's `NotImplemented` cannot live
// here — hence the `SendCommandError` alias below. An operation that models no errors
// generates an UNINHABITED enum here, which is correct and expected: there is nothing
// to construct until the model says otherwise.
//
// `AccessDeniedException` is widened in through `extra_errors`: this SERVICE models the
// shape — "the requester doesn't have permissions to perform the requested operation" — and
// a send is a signed call the caller's own identity policies decide, which is the refusal
// such a caller is answered with.
#[smithy_macros::operation_error(
    "com.amazonaws.ssm#SendCommand",
    extra_errors = ["AccessDeniedException"]
)]
#[derive(Debug)]
pub enum SendCommandErrorModeled {
    AccessDeniedException(AccessDeniedException),
    DuplicateInstanceId(DuplicateInstanceId),
    InternalServerError(InternalServerError),
    InvalidDocument(InvalidDocument),
    InvalidDocumentVersion(InvalidDocumentVersion),
    InvalidInstanceId(InvalidInstanceId),
    InvalidNotificationConfig(InvalidNotificationConfig),
    InvalidOutputFolder(InvalidOutputFolder),
    InvalidParameters(InvalidParameters),
    InvalidRole(InvalidRole),
    MaxDocumentSizeExceeded(MaxDocumentSizeExceeded),
    UnsupportedPlatformType(UnsupportedPlatformType),
}

/// This operation's error channel, as the generated `impl Operation` names it
/// (`crate::ops::send_command::SendCommandError`). Wrapping the modeled enum is what
/// lets a scaffolded operation answer 501 for one whose model declares no errors at all.
pub type SendCommandError = crate::scaffolded::Scaffolded<SendCommandErrorModeled>;

/// Lets `?` and `.into()` lift a modeled failure into the error channel, so an
/// implemented handler writes `Err(SomeModeledError.into())` rather than naming the
/// wrapper variant. See `crate::scaffolded` for how to drop the wrapper entirely once
/// this operation is implemented.
impl From<SendCommandErrorModeled> for SendCommandError {
    fn from(modeled: SendCommandErrorModeled) -> Self {
        crate::scaffolded::Scaffolded::Modeled(modeled)
    }
}

/// The `SendCommand` operation.
///
/// Owns the shared engine (the constructor seam) and implements
/// [`smithy_server_runtime::Operation`]. Generic over the engine type `Eng`, so this
/// crate names no concrete engine type: a migrated service that needs state picks a
/// concrete engine where it mounts the service, not here.
pub struct SendCommand<Eng> {
    engine: ::std::sync::Arc<Eng>,
}

impl<Eng> SendCommand<Eng> {
    /// Construct the operation from the shared engine. INFALLIBLE — the engine is a
    /// construction-time dependency, so engine access is guaranteed by the time any
    /// request runs. Called by the generated `EmulatedService::new(engine)` constructor.
    pub fn new(engine: ::std::sync::Arc<Eng>) -> Self {
        Self { engine }
    }
}

impl<Eng: ::std::marker::Send + ::std::marker::Sync + 'static> smithy_server_runtime::Operation
    for SendCommand<Eng>
{
    type Input = SendCommandInput;
    type Output = SendCommandOutput;
    type Error = SendCommandError;

    const NAME: &'static str = "SendCommand";
    const INPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::SEND_COMMAND_INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static ::aws_smithy_schema::Schema = super::types::SEND_COMMAND_OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = 200u16;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &smithy_server_runtime::OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        // `DocumentName`'s and `DocumentVersion`'s patterns, the `InstanceIds` and
        // `Targets` list lengths, `MaxConcurrency`'s and `MaxErrors`'s patterns and
        // `TimeoutSeconds`'s range are MODELLED constraints, so the centralized walk has
        // already refused anything outside them. What is checked here is what the model
        // cannot say: which document, which version, which parameters and which nodes
        // the request actually resolves to.
        let state = crate::state::service_state(&*self.engine).ok_or_else(|| {
            SendCommandErrorModeled::InternalServerError(InternalServerError {
                message: Some("the command store is unavailable".to_string()),
            })
        })?;

        // The caller's own identity-based policies decide this call before anything is
        // resolved and before anything is written, about the node the command is addressed
        // to — so the refusal does not depend on whether that node exists or is managed, and
        // a refused send mints no command. A send that names several nodes addresses each of
        // them, so each is decided; one that names none describes its nodes instead, which
        // addresses the account's resources rather than one record.
        //
        // "The IDs of the managed nodes where the command should run" is an identity, and a
        // target keyed by node id is the OTHER SPELLING of that same list
        // (`crate::state::commands::node_ids_a_target_names`) — so the nodes such a target
        // names are addressed exactly as the ones `InstanceIds` names, and a grant scoped to
        // the account's nodes covers a send that says which nodes either way. A send that
        // DESCRIBES nodes as well — by a tag, a resource group, or the wildcard that selects
        // every node whatever else the target's values name
        // (`crate::state::commands::target_describes_nodes`) — addresses whatever matches,
        // which is the account's resources.
        let signed_for = crate::state::request_region(ctx.parts());
        let described_targets = input.targets.clone().unwrap_or_default();
        let describes_nodes = described_targets
            .iter()
            .any(crate::state::commands::target_describes_nodes);
        // The nodes the send NAMES, in both spellings of that one list, and — for a send that
        // describes nodes as well — the account's resources beside them, because the nodes
        // those criteria select are not known from the request: every resource the send
        // addresses is decided, so naming one node the caller may command does not carry the
        // nodes a criterion matches.
        let mut addressed: Vec<String> = Vec::new();
        for id in input.instance_ids.iter().flatten() {
            addressed.push(crate::state::identity_authorization::instance_resource(
                &signed_for,
                id,
            ));
        }
        for target in &described_targets {
            for id in crate::state::commands::node_ids_a_target_names(target) {
                addressed.push(crate::state::identity_authorization::instance_resource(
                    &signed_for,
                    id,
                ));
            }
        }
        if describes_nodes || addressed.is_empty() {
            addressed.push(crate::state::identity_authorization::ANY_RESOURCE.to_string());
        }
        for resource in &addressed {
            if let Some(message) = crate::state::identity_authorization::refusal(
                &*self.engine,
                ctx,
                Self::NAME,
                resource,
            ) {
                return Err(SendCommandErrorModeled::AccessDeniedException(
                    AccessDeniedException { message },
                )
                .into());
            }
        }

        // "The ARN of the Identity and Access Management (IAM) service role to use to
        // publish … notifications" (`ServiceRoleArn`): a value that is not an IAM role
        // ARN names no role to publish them with.
        if let Some(role) = non_empty(input.service_role_arn.as_deref()) {
            if !::service_common::arn::IAM_ROLE.admits(role) {
                return Err(SendCommandErrorModeled::InvalidRole(InvalidRole {
                    message: Some(format!(
                        "ServiceRoleArn '{role}' {}",
                        ::service_common::arn::IAM_ROLE.phrase()
                    )),
                })
                .into());
            }
        }
        // "An Amazon Resource Name (ARN) for an Amazon Simple Notification Service
        // (Amazon SNS) topic. Run Command pushes notifications about command status changes
        // to this topic" (`NotificationConfig$NotificationArn`): the topic is what the
        // configuration publishes TO, so a block that asks for notifications — it names the
        // events to be notified of, or the type of notification — without naming a topic
        // configures no notification at all, and is refused for the member that is missing
        // rather than for the ones that are there. The modelled `NotificationEvents` and
        // `NotificationType` are enums the walk already refused a bad value for, so the ARN
        // is what is left to read: whether there is one, and whether it names a topic.
        //
        // Decided BEFORE any node the request names or describes is resolved, because the
        // notification block is a property of the REQUEST: a send whose notification
        // configuration cannot be served is refused for that configuration whatever state
        // the nodes it was addressed to are in, so the caller is told what to correct.
        if let Some(config) = input.notification_config.as_ref() {
            let arn = non_empty(config.notification_arn.as_deref());
            let asks_for_notifications = config
                .notification_events
                .as_deref()
                .is_some_and(|events| !events.is_empty())
                || non_empty(config.notification_type.as_deref()).is_some();
            if arn.is_none() && asks_for_notifications {
                return Err(SendCommandErrorModeled::InvalidNotificationConfig(
                    InvalidNotificationConfig {
                        message: Some(NOTIFICATION_ARN_IS_REQUIRED.to_string()),
                    },
                )
                .into());
            }
            if let Some(arn) = arn.filter(|arn| !SNS_TOPIC.admits(arn)) {
                return Err(SendCommandErrorModeled::InvalidNotificationConfig(
                    InvalidNotificationConfig {
                        message: Some(format!("NotificationArn '{arn}' {}", SNS_TOPIC.phrase())),
                    },
                )
                .into());
            }
        }
        // "The name of the CloudWatch Logs log group where you want to send command output"
        // (`CloudWatchOutputConfig$CloudWatchLogGroupName`): the member is an instruction to
        // WRITE into a log group, so a value outside the rule CloudWatch Logs holds a group
        // name to names no group this command's output could ever be delivered into — and a
        // send accepted with its output addressed nowhere is a command whose documented
        // output collection can never happen. Read with the rest of the CONFIGURATION, so
        // such a send is refused for it whatever state the nodes it was addressed to are in
        // (`crate::state::command_cloudwatch_output`).
        if let Some(why) = crate::state::command_cloudwatch_output::log_group_name_rejection(
            input.cloud_watch_output_config.as_ref(),
        ) {
            return Err(crate::scaffolded::Scaffolded::validation(why));
        }

        // A name no document of this endpoint resolves is refused with the error code alone.
        // The recorded refusal of such a send carries NO `Message` member at all (corpus
        // `simparity-wire-aws-v1`, fixture `ssm-vscan-traj-send-command-validation-order`
        // step `task#2`, whose replay the code-alone refusal is what makes pass), unlike the
        // refusals this operation words below about a document it DID resolve — a version it
        // lacks, a hash its content does not produce — each of which names what was wrong.
        let invalid_document = || {
            SendCommandErrorModeled::InvalidDocument(InvalidDocument { message: None })
        };
        // "This can be a public document or a custom document. To run a shared document
        // belonging to another account, specify the document Amazon Resource Name (ARN)"
        // (`DocumentName`), so either spelling names the same document. The document is
        // resolved through the endpoint the request was signed for by the one lookup every
        // document read uses, which also materialises what the clock already owes — a
        // document's move to `Active` and a command whose history is no longer retained —
        // before anything here resolves against the store. The account holds the documents
        // a caller created here AND the ones Systems Manager publishes, so a name the
        // catalogue carries resolves without any create.
        let region = signed_for;
        let now = ::std::time::SystemTime::now();
        // The registration an instance of this Region had already made by now was owed at
        // the same instant whether or not anybody called, and a send resolves its nodes
        // against the inventory, so it is materialised before anything here resolves one
        // (`crate::state::node_registration::settle_registrations`).
        crate::state::node_registration::settle_registrations(&*self.engine, &region);
        // Everything this store decides, decided with its guard held and HANDED BACK: the
        // invocations the send creates, the script each node's agent is to run, and the
        // command as it will be recorded. The guard ends with this block, so the deliveries
        // below — which reach the store that owns the guests, and yield between nodes — hold
        // no guard of this service's own.
        let (mut invocations, scripts, patch_baseline_runs, record) = {
        let mut store = state.lock();
        let Some(document) = store.resolve_document_for_request(&input.document_name, &region, now)
        else {
            return Err(invalid_document().into());
        };
        // "You can specify $DEFAULT, $LATEST, or a specific version number"
        // (`DocumentVersion`): each names one of the versions the document holds, and a
        // number it does not hold names none. A request that names no version runs the
        // document's default version, and the version resolved here is the one whose
        // content the command runs.
        let requested_version = non_empty(input.document_version.as_deref())
            .unwrap_or(crate::state::DOCUMENT_VERSION_DEFAULT);
        let Some(version) = document.select(requested_version) else {
            return Err(SendCommandErrorModeled::InvalidDocumentVersion(
                InvalidDocumentVersion {
                    message: Some(format!(
                        "Document {} has no version '{requested_version}'",
                        document.name
                    )),
                },
            )
            .into());
        };
        let document_version = requested_version.to_string();

        // "The Sha256 or Sha1 hash created by the system when the document was created"
        // (`DocumentHash`): a send that carries one is asking to run the document whose
        // content hashes to it, so a hash the resolved document's content does not produce
        // names a different document than the one that was resolved. This service holds
        // the Sha256 of a document's content (`crate::state::DOCUMENT_HASH_TYPE`) and no
        // Sha1 — "Sha1 hashes have been deprecated", and a document's `Sha1` is reported
        // unset — so a Sha1 hash is matched against nothing and left unchecked.
        if let Some(hash) = non_empty(input.document_hash.as_deref()) {
            let hash_type = input
                .document_hash_type
                .as_deref()
                .filter(|named| !named.is_empty())
                .unwrap_or(crate::state::DOCUMENT_HASH_TYPE);
            if hash_type == crate::state::DOCUMENT_HASH_TYPE && hash != version.hash {
                // Fixed text for this error class: the refusal states that the hash does not
                // match the document that was resolved, and interpolates nothing — neither
                // the document nor the hash the request carried.
                return Err(SendCommandErrorModeled::InvalidDocument(InvalidDocument {
                    message: Some(DOCUMENT_HASH_DOES_NOT_MATCH.to_string()),
                })
                .into());
            }
        }

        // The values the send supplies for the document's own parameters, read against the
        // version that was resolved. This is decided BEFORE any node the request names or
        // describes is resolved: what the document declares is a property of the document,
        // so a send whose parameters that document does not admit is refused for its
        // parameters whatever the state of the nodes it was addressed to
        // (corpus `simparity-wire-aws-v1`, fixture
        // `ssm-vscan-traj-send-command-validation-order` steps `task#3`, `task#4`, `task#7`,
        // each of which names unregistered nodes and is refused about its parameters).
        let supplied: ::std::collections::BTreeMap<String, Vec<String>> = input
            .parameters
            .clone()
            .unwrap_or_default()
            .into_iter()
            .collect();
        if crate::state::commands::parameters_are_rejected(&version.parsed, &supplied) {
            return Err(
                SendCommandErrorModeled::InvalidParameters(InvalidParameters {
                    message: Some(crate::state::commands::INVALID_PARAMETERS.to_string()),
                })
                .into(),
            );
        }

        // The nodes the request NAMES, each resolved against the node inventory: "the IDs
        // of the managed nodes where the command should run" is an identity, so one that
        // names no node this Region holds, or a node that cannot take a command, is
        // refused rather than skipped.
        let named: Vec<String> = input.instance_ids.clone().unwrap_or_default();
        for (position, id) in named.iter().enumerate() {
            if named[..position].contains(id) {
                // The modelled `DuplicateInstanceId` declares no message member, and the
                // service does word this refusal with the id that was repeated, so it travels
                // through the channel that carries such a sentence — the same sentence the
                // cancel of a command words it with
                // (`crate::state::commands::duplicate_instance_id`).
                return Err(crate::scaffolded::Scaffolded::duplicate_instance_id(
                    crate::state::commands::duplicate_instance_id(id),
                ));
            }
        }
        // A node takes a command through its agent's poll, so a node whose agent is not
        // reporting is one of the states `InvalidInstanceId` is documented for ("SSM Agent
        // isn't running… The managed node isn't in a valid state").
        if !named
            .iter()
            .all(|id| store.node_agent_is_responding(&region, id))
        {
            return Err(SendCommandErrorModeled::InvalidInstanceId(InvalidInstanceId {
                message: Some(crate::state::commands::NODES_NOT_IN_A_VALID_STATE.to_string()),
            })
            .into());
        }
        // "The document doesn't support the platform type of the given managed node IDs":
        // a refusal about the nodes the request NAMED, which is why it is not applied to
        // the nodes criteria selected.
        for id in &named {
            let Some(node) = store.managed_node(&region, id) else {
                continue;
            };
            if let Some(why) = crate::state::commands::unsupported_platform(
                &document.name,
                &version.parsed.platform_types,
                node,
            ) {
                return Err(SendCommandErrorModeled::UnsupportedPlatformType(
                    UnsupportedPlatformType { message: Some(why) },
                )
                .into());
            }
        }

        // The nodes the request DESCRIBES. Several targets narrow one another — each is a
        // criterion the node has to meet — and a criterion met by no registered node
        // leaves the command with no invocation at all.
        let targets: Vec<Target> = input.targets.clone().unwrap_or_default();
        let mut described: Option<Vec<String>> = None;
        for target in &targets {
            // A target keyed by node id NAMES its nodes instead of describing them
            // ([`crate::state::commands::node_ids_a_target_names`]), so each value is
            // resolved against the inventory exactly as a value of `InstanceIds` is: it is
            // the other spelling of the same list, and an id that names no node this Region
            // can send to is refused rather than selecting nothing.
            if !crate::state::commands::node_ids_a_target_names(target)
                .iter()
                .all(|id| store.node_agent_is_responding(&region, id))
            {
                return Err(SendCommandErrorModeled::InvalidInstanceId(InvalidInstanceId {
                    message: Some(crate::state::commands::NODES_NOT_IN_A_VALID_STATE.to_string()),
                })
                .into());
            }
            let selected = crate::state::commands::nodes_matching_target(&store, &region, target)
                .map_err(|_| {
                    crate::scaffolded::Scaffolded::validation(
                        crate::state::commands::INVALID_TARGET_KEY,
                    )
                })?;
            let selected: Vec<String> = selected.into_iter().map(str::to_string).collect();
            described = Some(match described {
                None => selected,
                Some(held) => held
                    .into_iter()
                    .filter(|id| selected.iter().any(|also| also == id))
                    .collect(),
            });
        }
        // "Targets is required if you don't provide one or more managed node IDs in the
        // call" (`Command$Targets`), so a send that names and describes nothing names no
        // node to run on at all, and the refusal names the two ways of saying which nodes
        // ([`crate::state::commands::NO_NODES_NAMED_OR_DESCRIBED`]).
        if named.is_empty() && targets.is_empty() {
            return Err(crate::scaffolded::Scaffolded::validation(
                crate::state::commands::NO_NODES_NAMED_OR_DESCRIBED,
            ));
        }

        // One invocation per resolved node, in node-id order: "if a user runs SendCommand
        // against three managed nodes, then a command invocation is created for each
        // requested managed node ID".
        let mut resolved: Vec<String> = named.clone();
        for id in described.unwrap_or_default() {
            if !resolved.iter().any(|held| held == &id) {
                resolved.push(id);
            }
        }
        let invocations: ::std::collections::BTreeMap<
            String,
            crate::state::commands::CommandInvocationRecord,
        > = resolved
            .iter()
            .map(|id| {
                let instance_name = store.managed_node(&region, id).and_then(|node| {
                    node.properties
                        .computer_name
                        .clone()
                        .or_else(|| node.properties.name.clone())
                });
                (
                    id.clone(),
                    crate::state::commands::CommandInvocationRecord::pending(
                        id.clone(),
                        instance_name,
                    ),
                )
            })
            .collect();

        // The script each node's agent runs, and the platform it runs it on: the step of
        // THIS document that the node's platform runs, with the document's parameters
        // resolved. Read while the node inventory is to hand, performed below with no guard
        // of this store held.
        //
        // Bounded before the document is read, the way the patch-baseline list below is and for
        // the same reason: a send selects its nodes by criteria the caller writes
        // (`Key=InstanceIds,Values=*` selects every node of the Region) and resolving the step
        // parses the document's content, so the nodes one request can make this process do that
        // for are capped at the deliveries it performs
        // (`commands::MAX_GUEST_DELIVERIES_PER_SEND`) rather than after the whole list has been
        // built. A node past the cap is left as the delivery below leaves it.
        let scripts: Vec<(String, crate::state::guest_execution::ShellStep)> = resolved
            .iter()
            .take(crate::state::commands::MAX_GUEST_DELIVERIES_PER_SEND)
            .filter_map(|id| {
                let node = store.managed_node(&region, id)?;
                let platform = node.properties.platform_type.as_deref()?;
                let step = crate::state::guest_execution::shell_step(
                    &version.content,
                    platform,
                    &supplied,
                    &version.parsed.parameters,
                )?;
                Some((id.clone(), step))
            })
            .collect();

        // The patch-baseline operation each node's agent performs, for a document that
        // declares one: the one step of THIS document whose action is the patch-baseline
        // operation on the node's platform, with its inputs resolved from the parameters the
        // send supplied ([`crate::state::patch_runs`]). Read while the node inventory is to
        // hand — the node's platform with it, since that is what decides which operating
        // system the node is patched against — and performed below, so a send of the document
        // Patch Manager publishes starts a patching operation rather than reaching a node
        // with nothing to do.
        //
        // Bounded before the document is read, not after: a send selects its nodes by
        // criteria the caller writes (`Key=InstanceIds,Values=*` selects every node of the
        // Region) and resolving the step reads the document's content, so the nodes one
        // request can make this process do that for are capped the way a delivery is
        // (`commands::MAX_GUEST_DELIVERIES_PER_SEND`). A node past the cap is left as the
        // delivery below leaves it.
        let patch_baseline_runs: Vec<(String, crate::state::patch_runs::PatchBaselineRun, String)> =
            resolved
                .iter()
                .take(crate::state::commands::MAX_GUEST_DELIVERIES_PER_SEND)
                .filter_map(|id| {
                    let node = store.managed_node(&region, id)?;
                    let platform = node.properties.platform_type.clone()?;
                    let run = crate::state::patch_runs::requested(
                        &version.content,
                        &platform,
                        &supplied,
                        &version.parsed.parameters,
                    )?;
                    Some((id.clone(), run, platform))
                })
                .collect();

        let command_id = store.mint_command_id();
        let record = crate::state::commands::CommandRecord {
            command_id,
            region: region.clone(),
            // `Command$DocumentName` is "the name of the document requested for execution",
            // and `SendCommandRequest$DocumentName` is the name OR the ARN of the document to
            // run ("you must specify the complete SSM document ARN" for one another account
            // shared) — so the command reports the document AS THE REQUEST NAMED IT, which is
            // the spelling a client that sent an ARN reads back. Which document that resolved
            // to is the store's answer, taken above; this is what the request asked for.
            document_name: input.document_name.clone(),
            document_version,
            step_names: version.parsed.step_names.clone(),
            comment: input.comment.clone(),
            parameters: supplied.clone(),
            instance_ids: named,
            targets,
            output_s3_bucket_name: input.output_s3_bucket_name.clone(),
            output_s3_key_prefix: input.output_s3_key_prefix.clone(),
            max_concurrency: input
                .max_concurrency
                .clone()
                .unwrap_or_else(|| crate::state::commands::DEFAULT_MAX_CONCURRENCY.to_string()),
            max_errors: input
                .max_errors
                .clone()
                .unwrap_or_else(|| crate::state::commands::DEFAULT_MAX_ERRORS.to_string()),
            timeout_seconds: input
                .timeout_seconds
                .unwrap_or(crate::state::commands::DEFAULT_TIMEOUT_SECONDS),
            service_role: input.service_role_arn.clone(),
            notification_config: input.notification_config.clone(),
            cloud_watch_output_config: input.cloud_watch_output_config.clone(),
            alarm_configuration: input.alarm_configuration.clone(),
            requested_at: now,
            status: crate::state::commands::COMMAND_STATUS_PENDING.to_string(),
            status_details: crate::state::commands::COMMAND_STATUS_PENDING.to_string(),
            invocations: ::std::collections::BTreeMap::new(),
            // Nobody has cancelled a command that is only now being sent.
            cancel_settles_at: None,
            // The status this send ANSWERS is the one its caller already read, so the first
            // status-change event this command publishes is the first status it moves to
            // (`crate::state::command_events`).
            published_status: crate::state::commands::COMMAND_STATUS_PENDING.to_string(),
            // Nothing has settled yet, so this command owes no metric datapoint yet
            // (`crate::state::command_metrics`).
            counted_in_command_metrics: false,
        };
        (invocations, scripts, patch_baseline_runs, record)
        };
        // The agent in each node's guest RUNS the script: performed with this store's guard
        // released, since the run reaches the store that owns the guest. What it answered is
        // recorded on the invocation, whose move off `Pending` the clock then owes
        // (`commands::INVOCATION_COMPLETES_AFTER`) — so the send itself still answers
        // `Pending`, the status Run Command answers a send with.
        //
        // A node nothing could deliver to — one this emulator holds no running, booted guest
        // for, one the document declares no step its platform runs, and one past the guests
        // a single send performs a script in
        // (`commands::MAX_GUEST_DELIVERIES_PER_SEND`, the guard on what one request can make
        // this process do) — is NOT left `Pending` for ever: "`ExpiresAfter` is calculated
        // based on the total timeout for the overall command" (`Command$ExpiresAfter`), so
        // its invocation is owed the delivery timeout the send ran with, after which it
        // reports that the command was never delivered. A node whose guest is only not up YET
        // — a machine whose launch is still coming up — is one whose agent takes the command
        // when that guest does come up, which the clock owes it
        // (`crate::state::command_deliveries`): the script stays with the invocation until
        // then.
        let due_at = now + crate::state::commands::INVOCATION_COMPLETES_AFTER;
        let undelivered_at = record.expires_after();
        let mut ran_on: Vec<String> = Vec::new();
        // Where this command's output is STREAMED, for a send that enabled CloudWatch output:
        // the group that configuration names, or the one Systems Manager creates for the
        // document a configuration that names none runs
        // (`crate::state::command_cloudwatch_output`). `None` for a send that enabled none,
        // which delivers nothing anywhere.
        let cloud_watch_log_group = crate::state::command_cloudwatch_output::log_group(
            record.cloud_watch_output_config.as_ref(),
            record.document(),
        );
        // What the GUEST PROGRAMS of this one request may spend between them
        // (`crate::state::guest_python::ProgramAllowance`): made here, before the first
        // delivery, and handed to every one of them — so the programs a request's script runs
        // are bounded across its deliveries rather than per delivery.
        let programs = crate::state::guest_python::ProgramAllowance::for_one_request();
        // The deliveries this send LEAVES OWED — one per node whose guest had not come up
        // when it reached it — armed below for the instants the clock owes them at
        // (`crate::state::command_deliveries::arm_owed_deliveries`).
        let mut armed: Vec<crate::state::command_deliveries::ArmedDelivery> = Vec::new();
        for (id, step) in scripts
            .into_iter()
            .take(crate::state::commands::MAX_GUEST_DELIVERIES_PER_SEND)
        {
            // One delivery per node, each performing a bounded run: the yield between them
            // is what keeps this handler's task cancellable and the runtime responsive while
            // a send to many nodes is being delivered.
            ::tokio::task::yield_now().await;
            // What this delivery installs in that guest, resolved with THIS request's own
            // context (`guest_execution::delivery_in_guest`), so the run itself borrows
            // nothing of the request.
            let delivery = crate::state::guest_execution::delivery_in_guest(
                &*self.engine,
                ctx,
                &region,
                &id,
                now,
                &programs,
            );
            // The RUN is synchronous and CPU-bound — the guest's shell session is performed
            // with the store guard of the service that owns the guest held, and a program of
            // the guest may wait a bounded span for an interpreter of this process — so it
            // happens on a BLOCKING thread rather than on a worker of this runtime: that is
            // what keeps this request cancellable and the runtime responsive while it runs.
            let engine = ::std::sync::Arc::clone(&self.engine);
            let node = id.clone();
            let commands = step.commands.clone();
            let performed = ::tokio::task::spawn_blocking(move || {
                crate::state::guest_execution::perform_delivery(
                    &*engine, &node, &commands, delivery,
                )
            })
            .await;
            // A run this process could not perform at all — no thread for it, or a thread that
            // ended without answering — is a node nothing was delivered to, exactly as one
            // with no guest to run in is.
            //
            // A node whose guest is not up YET is one whose agent has not picked the command
            // up: the script it is to run is kept on the invocation, which the clock then owes
            // a delivery once that guest has come up
            // (`crate::state::command_deliveries::settle_due_deliveries`). The invocation is
            // still left as a send leaves an undelivered one below, so a guest that never
            // comes up times out at the command's own delivery timeout.
            let Some(run) = performed.ok().flatten() else {
                if let Some(invocation) = invocations.get_mut(&id) {
                    invocation.awaits_delivery(crate::state::commands::AwaitedDelivery {
                        plugin_name: step.name.clone(),
                        commands: step.commands.clone(),
                        due_at,
                    });
                }
                // What such a delivery PRODUCES is read somewhere else entirely — the output
                // of a command whose send enabled CloudWatch output is streamed into a log
                // group, and a client watching that group calls CloudWatch Logs and nothing
                // of this service — so the delivery is armed for the instant it comes due at
                // rather than left to the next read of this command. What the agent is handed
                // is resolved HERE, with this request's own context, exactly as the step and
                // the lines it delivers are.
                armed.push(crate::state::command_deliveries::ArmedDelivery {
                    command_id: record.command_id.clone(),
                    instance_id: id.clone(),
                    plugin_name: step.name,
                    commands: step.commands,
                    due_at,
                    log_group: cloud_watch_log_group.clone(),
                    delivery: crate::state::guest_execution::delivery_in_guest(
                        &*self.engine,
                        ctx,
                        &region,
                        &id,
                        now,
                        &programs,
                    ),
                });
                continue;
            };
            if !invocations.contains_key(&id) {
                continue;
            }
            let outcome = crate::state::commands::InvocationOutcome {
                plugin_name: step.name,
                output: run.output,
                errors: run.errors,
                output_ends_with_newline: run.output_ends_with_newline,
                errors_end_with_newline: run.errors_end_with_newline,
                response_code: run.status,
                // The agent took the command as this send went through, and the run is over
                // when the script it ran stated it was
                // (`crate::state::commands::run_finishes_at`): a script that waits is an
                // invocation that is still running until that wait is out.
                due_at: crate::state::commands::run_finishes_at(now, run.took),
                delivered: true,
            };
            // What the plugin wrote is streamed into the log group the send asked for, each
            // of its two streams on its own — delivered with NO guard of this store held,
            // because the records go in through CloudWatch Logs' own ingest path.
            if let Some(log_group) = cloud_watch_log_group.as_deref() {
                crate::state::command_cloudwatch_output::streamed(
                    ctx.callback(),
                    &region,
                    log_group,
                    &record.command_id,
                    &id,
                    &outcome,
                )
                .await;
            }
            if let Some(invocation) = invocations.get_mut(&id) {
                invocation.delivered(outcome);
                ran_on.push(id);
            }
        }
        for (id, invocation) in invocations.iter_mut() {
            if ran_on.contains(id) {
                continue;
            }
            invocation.delivered(crate::state::commands::InvocationOutcome {
                // No step ran, so there is no step to name and no exit code to report.
                plugin_name: String::new(),
                output: Vec::new(),
                errors: Vec::new(),
                output_ends_with_newline: false,
                errors_end_with_newline: false,
                response_code: crate::state::commands::NO_RESPONSE_CODE,
                due_at: undelivered_at,
                delivered: false,
            });
        }

        // Which operating system each node is patched against and what its own package
        // database holds, both resolved with NO guard of this service held, because both are
        // read off the image the node was launched from — another service's state
        // ([`crate::state::patch_runs::node_operating_system`],
        // [`crate::state::node_packages::inventoried`]).
        type PatchBaselineRunOnNode = (
            String,
            crate::state::patch_runs::PatchBaselineRun,
            &'static str,
            Option<crate::state::node_packages::NodePackageDatabase>,
        );
        let patch_baseline_runs: Vec<PatchBaselineRunOnNode> = patch_baseline_runs
            .iter()
            .map(|(id, run, platform)| {
                let operating_system = crate::state::patch_runs::node_operating_system(
                    &*self.engine,
                    id,
                    Some(platform.as_str()),
                );
                let database =
                    crate::state::node_packages::inventoried(&*self.engine, id, now);
                (id.clone(), run.clone(), operating_system, database)
            })
            .collect();

        let mut store = state.lock();
        // The patch-baseline operation is performed against THIS service's own store — the
        // patch baselines, the node's patch group and the compliance report the patch reads
        // project — rather than in the node's guest, so it runs with this store's guard held.
        // What it reported is the node's new patch compliance
        // ([`crate::state::patch_runs::perform`]); the step is reported as having run on the
        // nodes it reached, and a node it could not report for is left as the delivery above
        // left it.
        for (id, run, operating_system, database) in &patch_baseline_runs {
            if !crate::state::patch_runs::perform(
                &mut store,
                &region,
                id,
                operating_system,
                *database,
                run,
                now,
            ) {
                continue;
            }
            // The instant the patching operation FINISHED, which is this one: the step was
            // performed just above and the report it left is already in this store, so the
            // run it is the invocation of has nothing left to do
            // ([`crate::state::commands::CommandInvocationRecord::delivered`] takes the
            // instant the run finished at). A step the node's AGENT performs is owed its
            // move off `Pending` at `due_at` instead, because the window between the send
            // and that instant is the one the command is in flight on the node in; a
            // patch-baseline run is in flight nowhere — nothing is delivered to a guest and
            // this service performed the whole of it — so nothing is owed for it.
            let finished_at = ::std::time::SystemTime::now();
            if let Some(invocation) = invocations.get_mut(id) {
                invocation.delivered(crate::state::commands::InvocationOutcome {
                    plugin_name: run.step_name.clone(),
                    // The patching operation reports what it found through the compliance
                    // report the patch reads project, not through a shell's output, so
                    // nothing is reported as having been written on the node.
                    output: Vec::new(),
                    errors: Vec::new(),
                    output_ends_with_newline: false,
                    errors_end_with_newline: false,
                    response_code: crate::state::commands::SUCCESSFUL_RESPONSE_CODE,
                    due_at: finished_at,
                    delivered: true,
                });
            }
        }
        let record = crate::state::commands::CommandRecord {
            invocations,
            ..record
        };
        let command = record.to_command();
        store.insert_command(record);
        // The guard this block took ends here, and the command is in the store: the
        // deliveries armed above are waited for from a task of their own, which finds the
        // command this send persisted when its instant comes.
        drop(store);
        crate::state::command_deliveries::arm_owed_deliveries(
            &self.engine,
            ctx.callback(),
            &region,
            armed,
        );

        Ok(SendCommandOutput {
            command: Some(command),
        })
    }
}

/// What `NotificationConfig$NotificationArn` has to name: a topic of Amazon Simple
/// Notification Service. Only the vendor is fixed — an SNS topic ARN's resource field is
/// the topic name itself (`arn:aws:sns:<region>:<account>:<topic>`), so there is no fixed
/// resource type to require.
const SNS_TOPIC: ::service_common::arn::Requirement = ::service_common::arn::Requirement {
    vendor: "sns",
    resource_type: None,
    label: "an Amazon Simple Notification Service topic",
};

/// How Run Command words a notification configuration that asks for notifications without
/// naming the topic to publish them to: fixed text naming the member the configuration needs
/// to enable what it asked for, with nothing of the request in it.
const NOTIFICATION_ARN_IS_REQUIRED: &str =
    "NotificationArn is a required parameter to enable notification.";

/// How Run Command words a send whose `DocumentHash` is not the hash of the document it
/// resolved: fixed text for that error class, which names neither the document nor the hash.
const DOCUMENT_HASH_DOES_NOT_MATCH: &str = "Document hash does not match";

// `non_empty` reads an optional member the request set to nothing the same way as one it
// omitted: an EMPTY `ServiceRoleArn`, `NotificationArn` or `DocumentVersion` names no role,
// no topic and no document version. The one reading of that lives in `crate::state`.
use crate::state::non_empty;
