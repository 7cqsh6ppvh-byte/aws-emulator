// SPDX-License-Identifier: CC0-1.0

//! The order-intake estate authored the way a template is written BY HAND — as YAML, with the
//! short-form intrinsic tags that spelling allows — deployed on the assembled emulator, the one
//! `core/router/src/lib.rs` builds for the binary.
//!
//! RULE under test: **a `CreateStack` of a well-formed template leaves the `*_IN_PROGRESS` status
//! it starts in for one of the TERMINAL members of `com.amazonaws.cloudformation#StackStatus` in
//! bounded time and every read on the deploy path (`DescribeStacks`, `DescribeStackEvents`,
//! `DescribeStackResources`) is answered at every poll while the operation is open — whatever FORM
//! the template body is authored in, because the body is read into one template before anything is
//! deployed. A template whose `Transform` section names the AWS SAM macro, acknowledged with
//! `CAPABILITY_AUTO_EXPAND`, is processed by that macro first, so the resources its `Events` blocks
//! only imply are created in the services that own them too. Whichever form it came in, the
//! deployed estate then SERVES: the published stage answers the submitted order, and what the
//! handler behind it published reaches the function the queue event mapped, whose write lands in
//! the declared table.**
//!
//! Why it matters: a client deploying an application hands CloudFormation the file it authored.
//! That file is YAML — "you can write CloudFormation templates in JSON or YAML" — and its
//! references are spelled with the short-form tags (`!Ref`, `!GetAtt`, `!Sub`) that spelling exists
//! for. A deployment that neither converges nor fails leaves that client with no estate AND no
//! diagnosable failure: every waiter it writes against `DescribeStacks` blocks until its own
//! timeout. The reported case was exactly that, on the hand-written order-intake template and on
//! its serverless equivalent.
//!
//! Seven crates have to agree for the rule to hold (CloudFormation reads the body, expands the
//! macro and drives the deployment, and Amazon API Gateway, AWS Lambda, Amazon SQS, Amazon
//! DynamoDB, Amazon CloudWatch Logs and Amazon CloudWatch each own resources the template declares
//! and each decide when theirs is ready), so the suite lives here rather than in any one of them.
//!
//! The rows differ along the one thing this suite adds to what its neighbours already hold — the
//! FORM the same estate is authored in: YAML with the short-form intrinsic tags, YAML with the long
//! form of the same intrinsics (which that spelling takes as ordinary mapping keys), and YAML
//! naming the AWS SAM macro, where the api, the integration, the invoke permission and the event
//! source mapping are only IMPLIED by the functions' `Events` blocks.
//!
//! Neighbours own the dimensions this suite deliberately does not repeat:
//! [`super::cfn_order_intake_estate_settles_terminally`] holds the same rule over the SIZE, DEPTH
//! and owning-service spread of a JSON-authored estate, and over a refused resource (and owns the
//! catalogue of terminal statuses and the settle-and-read poll both suites use),
//! [`super::sam_order_intake_estate_settles_and_serves`] over how much of the estate one serverless
//! template declares and which api its route is served by (and owns the application behind both),
//! and [`super::cfn_order_intake_estate_serves_its_submitted_order`] over how many orders the
//! estate is given.
//!
//! Nothing is waited out: every stack is asked for before any is polled, and each wait ends as soon
//! as the condition it is on holds rather than after a fixed span.

use serde_json::Value;
use smithy_server_runtime::MultiServiceRouter;

// Every caller and wait this suite drives the emulator through is written ONCE in this test crate —
// a suite that copies one drifts from the others: the awsQuery CloudFormation caller, the
// whole-emulator router, the settle-and-read poll and the readers of a stack's answer, the wait for
// AWS Lambda to finish bringing a function up, the sized thread a nested in-process chain is driven
// on, and the application the estate runs with its two calls.
use crate::cfn_order_intake_estate_settles_terminally::{
    described_alarm, recorded_reasons, reported_resources, settled_status,
};
use crate::cloudformation_apigatewayv2_resources::cloudformation;
use crate::cloudformation_lambda_function_log_destination::wait_until_active;
use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::router as emulator;
use crate::query_wire::{opt_element, outputs_of, physical_ids_of};
use crate::s3_notification_invokes_its_lambda_target::driven;
use crate::sam_order_intake_estate_settles_and_serves::{
    awaited_item, invoke, INTAKE_HANDLER, WORKER_HANDLER,
};

/// The macro the AWS Serverless Application Model is published as, as a template's `Transform`
/// section names it, and the capabilities a deployment acknowledges a template declaring a macro,
/// an execution role of its own and a NAMED one with.
const SAM_TRANSFORM: &str = "AWS::Serverless-2016-10-31";
const CAPABILITY_IAM: &str = "CAPABILITY_IAM";
const CAPABILITY_NAMED_IAM: &str = "CAPABILITY_NAMED_IAM";
const CAPABILITY_AUTO_EXPAND: &str = "CAPABILITY_AUTO_EXPAND";

/// The terminal member a deployment that went through settles on. The catalogue a settled status
/// has to come from is the sibling suite's, which [`settled_status`] holds every poll to.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// The reads on the deploy path, every one of which has to answer while a stack operation is open:
/// `DescribeStacks` is the one being polled, and these are the two a client reads beside it to find
/// out WHERE its deployment is.
const DEPLOY_READS: [&str; 2] = ["DescribeStackEvents", "DescribeStackResources"];

/// The namespace the AWS SAM macro's INPUT types live under: no resource of a deployed stack may
/// carry it, because the expansion consumed every such declaration.
const SERVERLESS_TYPE_PREFIX: &str = "AWS::Serverless::";

/// The logical ids the templates below declare their resources under.
const QUEUE: &str = "OrderQueue";
const TABLE: &str = "OrderTable";
const ROLE: &str = "OrderServiceRole";
const INTAKE: &str = "IntakeFunction";
const WORKER: &str = "WorkerFunction";
const TRIGGER: &str = "WorkerTrigger";
const LOG_GROUP: &str = "WorkerLogGroup";
const ALARM: &str = "FulfilledOrdersAlarm";
const API: &str = "OrdersApi";
const ORDERS_RESOURCE: &str = "OrdersResource";
const ORDERS_METHOD: &str = "OrdersMethod";
const INVOKE_PERMISSION: &str = "IntakeInvokePermission";
const DEPLOYMENT: &str = "OrdersDeployment";
const STAGE: &str = "OrdersStage";

/// The logical id the macro gives the api it synthesizes for an `Api` event that names no
/// `RestApiId` ("ServerlessRestApi"), and the stage that implicit api is deployed to ("Prod"): the
/// AWS SAM Developer Guide's own ("Generated AWS CloudFormation resources").
const IMPLICIT_API: &str = "ServerlessRestApi";
const IMPLICIT_STAGE: &str = "Prod";

/// The output keys every template below publishes: the invoke URL a client posts an order to, and
/// the identifiers of the resources whose own services are then read.
const INVOKE_URL_OUTPUT: &str = "InvokeUrl";
const TABLE_NAME_OUTPUT: &str = "TableName";
const ALARM_NAME_OUTPUT: &str = "AlarmName";

/// The stage the hand-written api is deployed to, the resource path its method is on, and the verb
/// a client submits an order with.
const STAGE_NAME: &str = "prod";
const PATH_PART: &str = "orders";
const VERB: &str = "POST";

/// The runtime and handler both functions are declared with, and how long one of their invocations
/// is given.
const RUNTIME: &str = "python3.12";
const HANDLER: &str = "index.handler";
const FUNCTION_TIMEOUT: u64 = 30;

/// The queue's declared visibility timeout and the group's declared retention, as the templates
/// state them.
const VISIBILITY_TIMEOUT: u64 = 30;
const RETENTION_IN_DAYS: u64 = 7;

/// The alarm the estate declares on the worker's own metric.
const ALARM_NAMESPACE: &str = "OrderService";
const ALARM_METRIC: &str = "FulfilledOrders";
const ALARM_PERIOD: u64 = 300;
const ALARM_EVALUATION_PERIODS: u64 = 1;

/// The attribute the order table is keyed on, and the attribute an order carries beside it.
const ORDER_KEY: &str = "orderId";
const ORDER_SKU: &str = "sku";

/// The status the intake handler answers — which the stage serves as its own — and the two
/// statuses the estate records on an order.
const ACCEPTED_STATUS: u16 = 202;
const ACCEPTED: &str = "accepted";
const FULFILLED: &str = "fulfilled";

/// Every resource TYPE a deployment of the hand-written estate must report: one per declaration.
const DECLARED_TYPES: &[&str] = &[
    "AWS::ApiGateway::Deployment",
    "AWS::ApiGateway::Method",
    "AWS::ApiGateway::Resource",
    "AWS::ApiGateway::RestApi",
    "AWS::ApiGateway::Stage",
    "AWS::CloudWatch::Alarm",
    "AWS::DynamoDB::Table",
    "AWS::IAM::Role",
    "AWS::Lambda::EventSourceMapping",
    "AWS::Lambda::Function",
    "AWS::Lambda::Permission",
    "AWS::Logs::LogGroup",
    "AWS::SQS::Queue",
];

/// Every resource TYPE a deployment of the serverless estate must report. The declarations name
/// only a queue, a simple table, two functions, a group and an alarm, so the api trio, the
/// execution roles, the invoke permission and the event source mapping in this set are resources
/// the macro synthesized from the functions' `Events` blocks — which is what "the resources the
/// template only implies are created in the services that own them" means for this row. The api
/// carries its routes in the definition body the macro generates rather than as
/// `AWS::ApiGateway::Resource`/`::Method` declarations, which is why those two are not here.
const EXPANDED_TYPES: &[&str] = &[
    "AWS::ApiGateway::Deployment",
    "AWS::ApiGateway::RestApi",
    "AWS::ApiGateway::Stage",
    "AWS::CloudWatch::Alarm",
    "AWS::DynamoDB::Table",
    "AWS::IAM::Role",
    "AWS::Lambda::EventSourceMapping",
    "AWS::Lambda::Function",
    "AWS::Lambda::Permission",
    "AWS::Logs::LogGroup",
    "AWS::SQS::Queue",
];

/// How a row's YAML spells the intrinsic functions that join its resources.
///
/// Both spellings mean the same thing: `!Ref x` is the SHORT FORM of `{"Ref": "x"}`, and a template
/// may use either, so a body authored with the tags and a body authored with the mapping keys have
/// to deploy the same estate.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Intrinsics {
    /// The tags YAML allows: `!Ref`, `!GetAtt` (whose argument is the dotted path), `!Sub`.
    ShortForm,
    /// The long form, as a JSON body spells it, written as YAML mappings.
    LongForm,
}

impl Intrinsics {
    /// What a `Ref` to `logical_id` is written as.
    fn reference(self, logical_id: &str) -> String {
        match self {
            Self::ShortForm => format!("!Ref {logical_id}"),
            Self::LongForm => format!("{{Ref: {logical_id}}}"),
        }
    }

    /// What an `Fn::GetAtt` reading `attribute` off `logical_id` is written as.
    fn attribute(self, logical_id: &str, attribute: &str) -> String {
        match self {
            Self::ShortForm => format!("!GetAtt {logical_id}.{attribute}"),
            Self::LongForm => format!("{{Fn::GetAtt: [{logical_id}, {attribute}]}}"),
        }
    }

    /// What an `Fn::Sub` over `text` is written as.
    fn substitution(self, text: &str) -> String {
        match self {
            Self::ShortForm => format!("!Sub '{text}'"),
            Self::LongForm => format!("{{Fn::Sub: '{text}'}}"),
        }
    }
}

/// `source` as the lines of a YAML block scalar indented `spaces` deep: the handler a template
/// carries inline is a block of text, and a block scalar is how YAML carries one.
fn indented(source: &str, spaces: usize) -> String {
    let padding = " ".repeat(spaces);
    source
        .trim_start_matches('\n')
        .lines()
        .map(|line| {
            if line.trim().is_empty() {
                String::new()
            } else {
                format!("{padding}{line}")
            }
        })
        .collect::<Vec<String>>()
        .join("\n")
}

/// The name the templates give their worker function, which is also where the group declared beside
/// it takes its name from.
fn worker_name(stack: &str) -> String {
    format!("{stack}-worker")
}

/// The whole order-intake estate as a hand-written CloudFormation template: a REST API with
/// `POST /orders` in front of an intake function that publishes to a queue, a worker function the
/// queue's event source mapping drains into a DynamoDB table, the log group the worker logs into,
/// and a CloudWatch alarm on the worker's own metric — with every reference between them spelled
/// the way `intrinsics` says.
fn declared_estate_yaml(stack: &str, intrinsics: Intrinsics) -> String {
    let queue_arn = intrinsics.attribute(QUEUE, "Arn");
    let queue_url = intrinsics.reference(QUEUE);
    let table_arn = intrinsics.attribute(TABLE, "Arn");
    let table_name = intrinsics.reference(TABLE);
    let role_arn = intrinsics.attribute(ROLE, "Arn");
    let worker_reference = intrinsics.reference(WORKER);
    let api = intrinsics.reference(API);
    let root_resource = intrinsics.attribute(API, "RootResourceId");
    let orders_resource = intrinsics.reference(ORDERS_RESOURCE);
    let intake_arn = intrinsics.attribute(INTAKE, "Arn");
    let deployment = intrinsics.reference(DEPLOYMENT);
    let alarm = intrinsics.reference(ALARM);
    let integration_uri = intrinsics.substitution(&format!(
        "arn:aws:apigateway:${{AWS::Region}}:lambda:path/2015-03-31/functions/\
         ${{{INTAKE}.Arn}}/invocations"
    ));
    let invoke_url = intrinsics.substitution(&format!(
        "https://${{{API}}}.execute-api.${{AWS::Region}}.amazonaws.com/{STAGE_NAME}/{PATH_PART}"
    ));
    let intake_source = indented(INTAKE_HANDLER, 10);
    let worker_source = indented(WORKER_HANDLER, 10);
    let worker_function = worker_name(stack);
    format!(
        "AWSTemplateFormatVersion: '2010-09-09'
Description: order intake, authored as a CloudFormation template
Resources:
  {QUEUE}:
    Type: AWS::SQS::Queue
    Properties:
      QueueName: {stack}-orders
      VisibilityTimeout: {VISIBILITY_TIMEOUT}
  {TABLE}:
    Type: AWS::DynamoDB::Table
    Properties:
      TableName: {stack}-orders
      BillingMode: PAY_PER_REQUEST
      AttributeDefinitions:
        - AttributeName: {ORDER_KEY}
          AttributeType: S
      KeySchema:
        - AttributeName: {ORDER_KEY}
          KeyType: HASH
  {ROLE}:
    Type: AWS::IAM::Role
    Properties:
      RoleName: {stack}-exec
      AssumeRolePolicyDocument:
        Version: '2012-10-17'
        Statement:
          - Effect: Allow
            Principal:
              Service: lambda.amazonaws.com
            Action: sts:AssumeRole
      Policies:
        - PolicyName: {stack}-run-the-order-service
          PolicyDocument:
            Version: '2012-10-17'
            Statement:
              - Effect: Allow
                Action:
                  - sqs:SendMessage
                  - sqs:ReceiveMessage
                  - sqs:DeleteMessage
                  - sqs:GetQueueAttributes
                Resource: {queue_arn}
              - Effect: Allow
                Action:
                  - dynamodb:PutItem
                  - dynamodb:GetItem
                  - dynamodb:UpdateItem
                  - dynamodb:DescribeTable
                Resource: {table_arn}
              - Effect: Allow
                Action:
                  - logs:CreateLogGroup
                  - logs:CreateLogStream
                  - logs:PutLogEvents
                Resource: '*'
  {INTAKE}:
    Type: AWS::Lambda::Function
    Properties:
      FunctionName: {stack}-intake
      Runtime: {RUNTIME}
      Handler: {HANDLER}
      Timeout: {FUNCTION_TIMEOUT}
      Role: {role_arn}
      Environment:
        Variables:
          QUEUE_URL: {queue_url}
      Code:
        ZipFile: |
{intake_source}
  {WORKER}:
    Type: AWS::Lambda::Function
    Properties:
      FunctionName: {worker_function}
      Runtime: {RUNTIME}
      Handler: {HANDLER}
      Timeout: {FUNCTION_TIMEOUT}
      Role: {role_arn}
      Environment:
        Variables:
          TABLE_NAME: {table_name}
      Code:
        ZipFile: |
{worker_source}
  {TRIGGER}:
    Type: AWS::Lambda::EventSourceMapping
    Properties:
      EventSourceArn: {queue_arn}
      FunctionName: {worker_reference}
      BatchSize: 1
      Enabled: true
  {LOG_GROUP}:
    Type: AWS::Logs::LogGroup
    Properties:
      LogGroupName: /aws/lambda/{worker_function}
      RetentionInDays: {RETENTION_IN_DAYS}
  {ALARM}:
    Type: AWS::CloudWatch::Alarm
    Properties:
      AlarmName: {stack}-fulfilled-orders
      AlarmDescription: no order was fulfilled in the window
      Namespace: {ALARM_NAMESPACE}
      MetricName: {ALARM_METRIC}
      Dimensions:
        - Name: Service
          Value: {stack}
      Statistic: Sum
      Period: {ALARM_PERIOD}
      EvaluationPeriods: {ALARM_EVALUATION_PERIODS}
      Threshold: 1.0
      ComparisonOperator: LessThanThreshold
      TreatMissingData: notBreaching
  {API}:
    Type: AWS::ApiGateway::RestApi
    Properties:
      Name: {stack}-orders-api
      Description: the order intake api
      EndpointConfiguration:
        Types:
          - REGIONAL
  {ORDERS_RESOURCE}:
    Type: AWS::ApiGateway::Resource
    Properties:
      RestApiId: {api}
      ParentId: {root_resource}
      PathPart: {PATH_PART}
  {ORDERS_METHOD}:
    Type: AWS::ApiGateway::Method
    Properties:
      RestApiId: {api}
      ResourceId: {orders_resource}
      HttpMethod: {VERB}
      AuthorizationType: NONE
      OperationName: submitOrder
      MethodResponses:
        - StatusCode: '{ACCEPTED_STATUS}'
      Integration:
        Type: AWS_PROXY
        IntegrationHttpMethod: POST
        Uri: {integration_uri}
  {INVOKE_PERMISSION}:
    Type: AWS::Lambda::Permission
    Properties:
      Action: lambda:InvokeFunction
      FunctionName: {intake_arn}
      Principal: apigateway.amazonaws.com
  {DEPLOYMENT}:
    Type: AWS::ApiGateway::Deployment
    DependsOn:
      - {ORDERS_METHOD}
    Properties:
      RestApiId: {api}
      Description: the deployment the stage serves
  {STAGE}:
    Type: AWS::ApiGateway::Stage
    Properties:
      RestApiId: {api}
      DeploymentId: {deployment}
      StageName: {STAGE_NAME}
      Description: the served stage
Outputs:
  {INVOKE_URL_OUTPUT}:
    Value: {invoke_url}
  {TABLE_NAME_OUTPUT}:
    Value: {table_name}
  {ALARM_NAME_OUTPUT}:
    Value: {alarm}
"
    )
}

/// The same estate as a hand-written SERVERLESS template: the api, its integration, the permission
/// that admits its invoke and the mapping that drains the queue are declared nowhere — they are
/// implied by the two functions' `Events` blocks, which is what the macro this body names expands.
fn serverless_estate_yaml(stack: &str, intrinsics: Intrinsics) -> String {
    let queue_arn = intrinsics.attribute(QUEUE, "Arn");
    let queue_url = intrinsics.reference(QUEUE);
    let queue_name = intrinsics.attribute(QUEUE, "QueueName");
    let table_name = intrinsics.reference(TABLE);
    let alarm = intrinsics.reference(ALARM);
    let invoke_url = intrinsics.substitution(&format!(
        "https://${{{IMPLICIT_API}}}.execute-api.${{AWS::Region}}.amazonaws.com/\
         {IMPLICIT_STAGE}/{PATH_PART}"
    ));
    let intake_source = indented(INTAKE_HANDLER, 8);
    let worker_source = indented(WORKER_HANDLER, 8);
    let worker_function = worker_name(stack);
    format!(
        "AWSTemplateFormatVersion: '2010-09-09'
Transform: {SAM_TRANSFORM}
Description: order intake, authored as a serverless application
Resources:
  {QUEUE}:
    Type: AWS::SQS::Queue
    Properties:
      QueueName: {stack}-orders
      VisibilityTimeout: {VISIBILITY_TIMEOUT}
  {TABLE}:
    Type: AWS::Serverless::SimpleTable
    Properties:
      TableName: {stack}-orders
      PrimaryKey:
        Name: {ORDER_KEY}
        Type: String
  {INTAKE}:
    Type: AWS::Serverless::Function
    Properties:
      FunctionName: {stack}-intake
      Runtime: {RUNTIME}
      Handler: {HANDLER}
      Timeout: {FUNCTION_TIMEOUT}
      InlineCode: |
{intake_source}
      Environment:
        Variables:
          QUEUE_URL: {queue_url}
      Policies:
        - SQSSendMessagePolicy:
            QueueName: {queue_name}
      Events:
        Submit:
          Type: Api
          Properties:
            Path: /{PATH_PART}
            Method: post
  {WORKER}:
    Type: AWS::Serverless::Function
    Properties:
      FunctionName: {worker_function}
      Runtime: {RUNTIME}
      Handler: {HANDLER}
      Timeout: {FUNCTION_TIMEOUT}
      InlineCode: |
{worker_source}
      Environment:
        Variables:
          TABLE_NAME: {table_name}
      Policies:
        - SQSPollerPolicy:
            QueueName: {queue_name}
        - DynamoDBCrudPolicy:
            TableName: {table_name}
      Events:
        Orders:
          Type: SQS
          Properties:
            Queue: {queue_arn}
            BatchSize: 1
  {LOG_GROUP}:
    Type: AWS::Logs::LogGroup
    Properties:
      LogGroupName: /aws/lambda/{worker_function}
      RetentionInDays: {RETENTION_IN_DAYS}
  {ALARM}:
    Type: AWS::CloudWatch::Alarm
    Properties:
      AlarmName: {stack}-fulfilled-orders
      AlarmDescription: no order was fulfilled in the window
      Namespace: {ALARM_NAMESPACE}
      MetricName: {ALARM_METRIC}
      Dimensions:
        - Name: Service
          Value: {stack}
      Statistic: Sum
      Period: {ALARM_PERIOD}
      EvaluationPeriods: {ALARM_EVALUATION_PERIODS}
      Threshold: 1.0
      ComparisonOperator: LessThanThreshold
      TreatMissingData: notBreaching
Outputs:
  {INVOKE_URL_OUTPUT}:
    Value: {invoke_url}
  {TABLE_NAME_OUTPUT}:
    Value: {table_name}
  {ALARM_NAME_OUTPUT}:
    Value: {alarm}
"
    )
}

/// One row: the form the estate is authored in, the capabilities its deployment acknowledges, and
/// the resource types the deployed stack must report.
struct Row {
    case: &'static str,
    /// The template body, built from the stack name the row runs under.
    template: fn(&str, Intrinsics) -> String,
    /// How that body spells the references between its resources.
    intrinsics: Intrinsics,
    /// Whether the body names a macro, which is what the deployment has to be acknowledged with
    /// `CAPABILITY_AUTO_EXPAND` for.
    transformed: bool,
    types: &'static [&'static str],
}

const ROWS: &[Row] = &[
    Row {
        case: "the estate authored as YAML with the short-form intrinsic tags",
        template: declared_estate_yaml,
        intrinsics: Intrinsics::ShortForm,
        transformed: false,
        types: DECLARED_TYPES,
    },
    Row {
        case: "the same estate authored as YAML with the long form of the same intrinsics",
        template: declared_estate_yaml,
        intrinsics: Intrinsics::LongForm,
        transformed: false,
        types: DECLARED_TYPES,
    },
    Row {
        case: "the same estate authored as YAML naming the AWS SAM macro, its api, integration, \
               permission and mapping only implied",
        template: serverless_estate_yaml,
        intrinsics: Intrinsics::ShortForm,
        transformed: true,
        types: EXPANDED_TYPES,
    },
];

/// Ask for `stack` to be created from `body`, and answer the `StackId` the call published.
async fn create_stack(
    router: &MultiServiceRouter,
    case: &str,
    stack: &str,
    body: &str,
    transformed: bool,
) -> String {
    // The estate declares the execution role its functions run as, and the hand-written one names
    // it: the two acknowledgements that deployment needs. A body naming a macro is acknowledged
    // with CAPABILITY_AUTO_EXPAND instead, the roles that macro synthesizes carrying no names of
    // their own.
    let mut members: Vec<(&str, &str)> = vec![
        ("StackName", stack),
        ("TemplateBody", body),
        ("Capabilities.member.1", CAPABILITY_IAM),
    ];
    members.push(if transformed {
        ("Capabilities.member.2", CAPABILITY_AUTO_EXPAND)
    } else {
        ("Capabilities.member.2", CAPABILITY_NAMED_IAM)
    });
    let (http, answered) = cloudformation(router, "CreateStack", &members).await;
    assert_eq!(
        http, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {http} with body {answered}"
    );
    let stack_id = opt_element(&answered, "StackId").unwrap_or_default();
    assert!(
        !stack_id.is_empty(),
        "case {case:?}: expected CreateStack to publish a StackId, got {answered}"
    );
    stack_id
}

/// A required output of a settled stack.
fn published(case: &str, described: &str, key: &str) -> String {
    outputs_of(described)
        .get(key)
        .cloned()
        .unwrap_or_else(|| {
            panic!("case {case:?}: the stack published no {key} output in {described}")
        })
}

/// Every form the estate is authored in deploys the same way: the stack settles on a modelled
/// terminal `StackStatus` with the deploy path answering at every poll while it does, the estate's
/// resources are each created in the service that owns them, and the deployed estate then serves
/// the submitted order through to the worker's write.
///
/// Driven on a sized thread; see [`driven`]: this nests CloudFormation's calls into six services,
/// the stage's integration into Lambda, the intake handler's own publication into Amazon SQS and
/// the mapping's delivery back into Lambda.
#[test]
fn every_yaml_authored_estate_settles_terminally_and_serves_its_submitted_order() {
    driven("yaml-order-intake", || {
        Box::pin(every_yaml_authored_estate_settles_terminally_and_serves_its_submitted_order_body())
    });
}

async fn every_yaml_authored_estate_settles_terminally_and_serves_its_submitted_order_body() {
    let router = emulator();

    // Every stack is asked for before any is polled, so the spans their resources take run together
    // rather than one row's after the next row's.
    let mut deployed: Vec<(&Row, String)> = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        let stack = format!("yaml-order-intake-{index}");
        let body = (row.template)(&stack, row.intrinsics);
        create_stack(&router, row.case, &stack, &body, row.transformed).await;
        deployed.push((row, stack));
    }

    for (row, stack) in &deployed {
        let case = row.case;
        let (settled, described) = settled_status(&router, case, stack, &DEPLOY_READS).await;
        assert_eq!(
            settled, CREATE_COMPLETE,
            "case {case:?}: expected the deployment to settle in {CREATE_COMPLETE}, got \
             {settled:?} in {described} with the recorded reasons {:?}",
            recorded_reasons(&router, stack).await
        );

        // What the deployment holds: every resource created in the service that owns it, under the
        // identifier that service assigned, and the types the body's own form deploys to.
        let (http, resources) =
            cloudformation(&router, "DescribeStackResources", &[("StackName", stack)]).await;
        assert_eq!(
            http, 200,
            "case {case:?}: expected HTTP 200 from DescribeStackResources, got {http} with body \
             {resources}"
        );
        let reported = reported_resources(&resources);
        assert!(
            !reported.is_empty(),
            "case {case:?}: expected the deployed stack to report its resources, got {resources}"
        );
        for (logical, (kind, status, physical)) in &reported {
            assert_eq!(
                status, CREATE_COMPLETE,
                "case {case:?}: expected {logical} ({kind}) to be {CREATE_COMPLETE} once the \
                 deployment completed, got {status:?} in {resources}"
            );
            assert!(
                !physical.is_empty(),
                "case {case:?}: expected {logical} ({kind}) to report the identifier its owning \
                 service assigned, got {physical:?} in {resources}"
            );
            assert!(
                !kind.starts_with(SERVERLESS_TYPE_PREFIX),
                "case {case:?}: expected no {SERVERLESS_TYPE_PREFIX}* type in a deployed stack, \
                 got {logical} as {kind:?} in {resources}"
            );
        }
        let mut kinds: Vec<&str> = reported.values().map(|(kind, _, _)| kind.as_str()).collect();
        kinds.sort_unstable();
        kinds.dedup();
        assert_eq!(
            kinds, row.types,
            "case {case:?}: expected the deployment to hold exactly the types this body deploys \
             to, got {kinds:?} in {resources}"
        );

        // The alarm the deployment reports created is one Amazon CloudWatch HOLDS, carrying the
        // scalars the body declared — so the numbers a YAML body states travelled as numbers.
        let alarm_name = published(case, &described, ALARM_NAME_OUTPUT);
        let alarm = described_alarm(&router, case, &alarm_name)
            .await
            .unwrap_or_else(|| {
                panic!("case {case:?}: CloudWatch reported no alarm named {alarm_name:?}")
            });
        assert_eq!(
            alarm.get("Namespace").and_then(Value::as_str),
            Some(ALARM_NAMESPACE),
            "case {case:?}: expected the alarm to watch the declared namespace, got {alarm}"
        );
        assert_eq!(
            alarm.get("MetricName").and_then(Value::as_str),
            Some(ALARM_METRIC),
            "case {case:?}: expected the alarm to watch the declared metric, got {alarm}"
        );
        assert_eq!(
            alarm.get("Period").and_then(Value::as_u64),
            Some(ALARM_PERIOD),
            "case {case:?}: expected the alarm to echo the declared period, got {alarm}"
        );
        assert_eq!(
            alarm.get("EvaluationPeriods").and_then(Value::as_u64),
            Some(ALARM_EVALUATION_PERIODS),
            "case {case:?}: expected the declared evaluation periods, got {alarm}"
        );

        // ...and the estate SERVES: the function behind the published route is one AWS Lambda has
        // finished bringing up, the stage answers the submitted order with that function's own
        // envelope, and what the function published reaches the worker the queue's mapping names,
        // whose write lands in the declared table.
        let intake = physical_ids_of(&resources)
            .get(INTAKE)
            .cloned()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the stack published no physical id for {INTAKE} in {resources}"
                )
            });
        wait_until_active(&router, case, &intake).await;

        let invoke_url = published(case, &described, INVOKE_URL_OUTPUT);
        let table = published(case, &described, TABLE_NAME_OUTPUT);
        let order = format!("{stack}-order");
        let sku = "a sku with spaces";
        let submitted = serde_json::json!({ ORDER_KEY: order, ORDER_SKU: sku }).to_string();
        let (status, answered) = invoke(&router, &invoke_url, VERB, &submitted).await;
        assert_eq!(
            status, ACCEPTED_STATUS,
            "case {case:?}: expected the deployed stage to answer HTTP {ACCEPTED_STATUS} at \
             {VERB} {invoke_url} for {order:?}, got {status} with {answered:?}"
        );
        let served: Value = serde_json::from_str(&answered).unwrap_or(Value::Null);
        assert_eq!(
            served.get(ORDER_KEY).and_then(Value::as_str),
            Some(order.as_str()),
            "case {case:?}: expected the intake's own answer for {order:?}, got {answered:?}"
        );
        assert_eq!(
            served.get("status").and_then(Value::as_str),
            Some(ACCEPTED),
            "case {case:?}: expected the intake to report the order {ACCEPTED}, got {answered:?}"
        );

        let item = awaited_item(&router, case, &table, &order).await;
        assert_eq!(
            item,
            serde_json::json!({
                ORDER_KEY: { "S": order },
                ORDER_SKU: { "S": sku },
                "status": { "S": FULFILLED },
            }),
            "case {case:?}: expected the worker's own row for {order:?} in {table}, got {item}"
        );
    }
}
