// SPDX-License-Identifier: CC0-1.0

//! The per-service quota ROW TABLES of the seeded default-quota catalog, and the
//! `UsageMetric` constructors they share.
//!
//! One function per `ServiceCode`, each returning the quotas that service publishes in
//! the order the catalog publishes them; [`super::seed_quota_catalog`] binds each to its
//! service code. They live here rather than beside the catalog's own machinery so that
//! the data — which is the bulk of the catalog and the part that grows with every
//! service code — is separate from the code that reads it.
//!
//! THE ONE RULE EVERY ROW OBEYS: a row published under a `QuotaCode` carries the
//! `QuotaName`, `Value`, `Unit`, `Adjustable`, `GlobalQuota`, `Period`, `UsageMetric`
//! and `Description` of the quota AWS publishes UNDER THAT CODE, never another quota's.
//! The code is the identity a client resolves a limit by, so where a row's published
//! facts are known only for one code, that code is what they are published under and no
//! neighbouring row borrows them.
//!
//! WHAT THE SOURCES DO NOT STATE. Which `QuotaCode` a service publishes a quota under, and
//! what that quota's published text and limit are, is in no Smithy model: it is registry
//! data, stated only by AWS's published catalog and the recorded listings of it. So:
//!
//! * EVERY code a catalog publishes keeps a row. A code AWS publishes that answered a row
//!   before goes on answering one, because a code that resolves to nothing makes a quota
//!   that exists in AWS look nonexistent.
//! * a code whose quota no source names carries the row it has carried — and when a sourced
//!   binding takes that plane to its own code, the plane that binding displaced. Such a row
//!   is marked where it is built: it is not a claim that AWS publishes that plane under that
//!   code, and it is replaced the moment the quota the code publishes can be sourced.
//! * a PLANE left with no code of its own is published under NO row. Minting a code would
//!   assert an identity AWS never assigned.
//!
//! Member by member, the same: where a code's quota is sourced but one of its published
//! members is not, the row carries the members that are sourced and keeps the one that is
//! not, marked where it is built, rather than inventing a limit here.
//!
//! A SENTENCE IS THE ONE MEMBER THAT HAS A THIRD OPTION, and it is the one every service's
//! rows take. A `Description` a code's row keeps from a binding it no longer holds is the
//! sentence of ANOTHER quota, which is the fault this file exists to avoid, and a row that
//! publishes none at all makes a quota AWS describes look undescribed. So where a row's quota
//! is sourced but the sentence AWS publishes under its code is not, the row carries the
//! sentence of its own CLASS as the service words that class — the form the same service's
//! SOURCED rows of the same shape are published in, never a wording chosen for this one row —
//! and it is marked where it is built so the class it was taken from is named beside it and
//! the row is replaced the moment its own sentence can be sourced. Such a sentence is a choice
//! of this catalog rather than a published fact, so the suites that pin these rows pin every
//! other member and assert nothing about it.
//!
//! A ROW WHOSE QUOTA IS SOURCED BUT WHOSE LIMIT IS NOT has nothing to keep, and `Value` is
//! not an optional member a row may leave out: a quota that exists in AWS cannot be
//! published with no limit at all. Such a row therefore carries the limit of its own CLASS
//! as the service publishes that class — the rate the same service's recorded rows publish
//! for the sibling operations of the plane, the figure its other rows of the same shape
//! carry — never a number chosen here, and it is marked where it is built so the class it
//! was taken from is named beside it and the row is replaced the moment its own figure can
//! be sourced. The alternative, publishing no row, is worse: it makes a quota AWS publishes
//! look nonexistent, which is the fault this file exists to avoid.

use super::{quota, QuotaRow, LEVEL_ACCOUNT, LEVEL_ALL};
use crate::ops::types::MetricInfo;

// The row tables of the services whose catalogs run long enough to own a file: one module
// per `ServiceCode`, so a service's rows and the facts behind them sit together. They read
// the row builder and the shared `UsageMetric` / rate constructors below out of this
// module, which is what keeps one construction of each class for the whole catalog.
mod access_analyzer;
mod acm;
mod acm_pca;
mod aco_automation;
mod agent_registry;
mod aidevops;
mod aiops;
mod airflow;
mod airflow_serverless;
mod amplify;
mod amplifyuibuilder;
mod aoss;
mod application_signals;
mod appstudio;
mod auditmanager;
mod autoscaling_plans;
mod aws_cloud_map;
mod aws_marketplace;
mod aws_mcp;
mod axis;
mod b2bi;
mod batch;
mod bedrock_websearch;
mod cassandra;
mod chime;
mod cloud9;
mod cloudhsm;
mod cloudshell;
mod cloudtrail;
mod cloudwatch;
mod cloudwatchpredictions;
mod codeartifact;
mod codecatalyst;
mod codedeploy;
mod codeguru_profiler;
mod codeguru_reviewer;
mod codepipeline;
mod cognito_identity;
mod cognito_idp;
mod cognito_sync;
mod comprehend;
mod connect_campaigns;
mod comprehendmedical;
mod controltower;
mod databrew;
mod dataexchange;
mod datapipeline;
mod datasync;
mod dax;
mod devicefarm;
mod directconnect;
mod discovery;
mod dlm;
mod dms;
mod docdb;
mod docdb_elastic;
mod drs;
mod dsql;
mod dynamodb;
mod ebs;
mod ec2_ipam;
mod ecr;
mod eks;
mod eks_mcp;
mod elasticache;
mod elasticbeanstalk;
mod elasticfilesystem;
mod elasticloadbalancing;
mod elemental_inference;
mod emr_containers;
mod entityresolution;
mod es;
mod evidently;
mod fargate;
mod frauddetector;
mod gameliftstreams;
mod kms;
mod monitoring;
mod quicksight;
mod ram;
mod rds;
mod redshift;
mod route53resolver;
mod s3;
mod sagemaker;
mod scheduler;
mod secretsmanager;
mod sns;
mod sqs;
mod sso;
mod storagegateway;
mod timestream;
mod vpc;
mod vpc_lattice;
mod wafv2;
mod workspaces;
mod xray;

pub(super) use access_analyzer::access_analyzer_quotas;
pub(super) use acm::acm_quotas;
pub(super) use acm_pca::acm_pca_quotas;
pub(super) use aco_automation::aco_automation_quotas;
pub(super) use agent_registry::agent_registry_quotas;
pub(super) use aidevops::aidevops_quotas;
pub(super) use aiops::aiops_quotas;
pub(super) use airflow::airflow_quotas;
pub(super) use airflow_serverless::airflow_serverless_quotas;
pub(super) use amplify::amplify_quotas;
pub(super) use amplifyuibuilder::amplifyuibuilder_quotas;
pub(super) use aoss::aoss_quotas;
pub(super) use application_signals::application_signals_quotas;
pub(super) use appstudio::appstudio_quotas;
pub(super) use auditmanager::auditmanager_quotas;
pub(super) use autoscaling_plans::autoscaling_plans_quotas;
pub(super) use aws_cloud_map::aws_cloud_map_quotas;
pub(super) use aws_marketplace::aws_marketplace_quotas;
pub(super) use aws_mcp::aws_mcp_quotas;
pub(super) use axis::axis_quotas;
pub(super) use b2bi::b2bi_quotas;
pub(super) use batch::batch_quotas;
pub(super) use bedrock_websearch::bedrock_websearch_quotas;
pub(super) use cassandra::cassandra_quotas;
pub(super) use chime::chime_quotas;
pub(super) use cloud9::cloud9_quotas;
pub(super) use cloudhsm::cloudhsm_quotas;
pub(super) use cloudshell::cloudshell_quotas;
pub(super) use cloudtrail::cloudtrail_quotas;
pub(super) use cloudwatch::cloudwatch_quotas;
pub(super) use cloudwatchpredictions::cloudwatchpredictions_quotas;
pub(super) use codeartifact::codeartifact_quotas;
pub(super) use codecatalyst::codecatalyst_quotas;
pub(super) use codedeploy::codedeploy_quotas;
pub(super) use codeguru_profiler::codeguru_profiler_quotas;
pub(super) use codeguru_reviewer::codeguru_reviewer_quotas;
pub(super) use codepipeline::codepipeline_quotas;
pub(super) use cognito_identity::cognito_identity_quotas;
pub(super) use cognito_idp::cognito_idp_quotas;
pub(super) use cognito_sync::cognito_sync_quotas;
pub(super) use comprehend::comprehend_quotas;
pub(super) use comprehendmedical::comprehendmedical_quotas;
pub(super) use connect_campaigns::connect_campaigns_quotas;
pub(super) use controltower::controltower_quotas;
pub(super) use databrew::databrew_quotas;
pub(super) use dataexchange::dataexchange_quotas;
pub(super) use datapipeline::datapipeline_quotas;
pub(super) use datasync::datasync_quotas;
pub(super) use dax::dax_quotas;
pub(super) use devicefarm::devicefarm_quotas;
pub(super) use directconnect::directconnect_quotas;
pub(super) use discovery::discovery_quotas;
pub(super) use dlm::dlm_quotas;
pub(super) use dms::dms_quotas;
pub(super) use docdb::docdb_quotas;
pub(super) use docdb_elastic::docdb_elastic_quotas;
pub(super) use drs::drs_quotas;
pub(super) use dsql::dsql_quotas;
pub(super) use dynamodb::dynamodb_quotas;
pub(super) use ebs::ebs_quotas;
pub(super) use ec2_ipam::ec2_ipam_quotas;
pub(super) use ecr::ecr_quotas;
pub(super) use eks::eks_quotas;
pub(super) use eks_mcp::eks_mcp_quotas;
pub(super) use elasticache::elasticache_quotas;
pub(super) use elasticbeanstalk::elasticbeanstalk_quotas;
pub(super) use elasticfilesystem::elasticfilesystem_quotas;
pub(super) use elasticloadbalancing::elasticloadbalancing_quotas;
pub(super) use elemental_inference::elemental_inference_quotas;
pub(super) use emr_containers::emr_containers_quotas;
pub(super) use entityresolution::entityresolution_quotas;
pub(super) use es::es_quotas;
pub(super) use evidently::evidently_quotas;
pub(super) use fargate::fargate_quotas;
pub(super) use frauddetector::frauddetector_quotas;
pub(super) use gameliftstreams::gameliftstreams_quotas;
pub(super) use kms::kms_quotas;
pub(super) use monitoring::monitoring_quotas;
pub(super) use quicksight::quicksight_quotas;
pub(super) use ram::ram_quotas;
pub(super) use rds::rds_quotas;
pub(super) use redshift::redshift_quotas;
pub(super) use route53resolver::route53resolver_quotas;
pub(super) use s3::s3_quotas;
pub(super) use sagemaker::sagemaker_quotas;
pub(super) use scheduler::scheduler_quotas;
pub(super) use secretsmanager::secretsmanager_quotas;
pub(super) use sns::sns_quotas;
pub(super) use sqs::sqs_quotas;
pub(super) use sso::sso_quotas;
pub(super) use storagegateway::storagegateway_quotas;
pub(super) use timestream::timestream_quotas;
pub(super) use vpc::vpc_quotas;
pub(super) use vpc_lattice::vpc_lattice_quotas;
pub(super) use wafv2::wafv2_quotas;
pub(super) use workspaces::workspaces_quotas;
pub(super) use xray::xray_quotas;

/// The sentence a service publishes for a quota that COUNTS something, WITHOUT a closing
/// full stop: `The maximum number of <what the quota counts>`.
///
/// SOURCE: the recorded default-quota listings of `autoscaling` and of `apigateway`, whose
/// sentences for the per-group SNS-topic plane and for the portal-product plane are
/// exactly this form around that quota's own counted phrase, with no closing stop.
///
/// It is the form of THOSE services' rows, not a default for a row whose own published
/// sentence nothing available here states: a service that publishes its sentences in a
/// voice of its own words them in that voice ([`appmesh_plane`] and [`backup_plane`] count
/// with no leading article, [`apprunner_plane`] names where the resources are created,
/// [`scalable_targets`] names the namespace the targets belong to), and a row whose own
/// published sentence nothing available here states carries none rather than a sentence
/// worded here.
fn maximum_number_phrase(counted: &str) -> String {
    format!("The maximum number of {counted}")
}

/// Amazon API Gateway's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `apigateway` service code
/// (what `aws service-quotas list-aws-default-service-quotas --service-code
/// apigateway` reports, which is the "Amazon API Gateway quotas" table of the API
/// Gateway Developer Guide). Every row carries the `L-` code AWS publishes the quota
/// under beside its published name, default value, unit and adjustability, so a
/// client that read a code out of AWS's catalog resolves the same quota here.
///
/// Where the recorded default-quota listing of this service code states WHICH quota a code
/// is published under, that is the binding the row carries: the developer-portal planes
/// (`L-7D4D47CD`, `L-B4D69DB7`, and the authorizers of ONE portal under `L-8F8AAAFE`), the
/// API-key count (`L-1D180A63`) and the stage-variable planes (`L-95BA6EA5`, `L-B2CF62DC`)
/// are published as that listing states, with its adjustability and its sentence, and so
/// are the request-payload size (`L-46624B39`, published in megabytes and as NOT
/// adjustable), the account's client certificates (`L-824C9E42`), the integration timeout
/// in milliseconds (`L-E5AE38E3`), the Regional APIs of a Region (`L-AA0FF27B`, published
/// as NOT adjustable) and the length of a method ARN (`L-5244589D`, published in bytes and
/// as not adjustable, with the sentence it states for the plane). That listing also states
/// the quota published under seven codes this catalog had bound to other planes: the size a
/// resource policy may reach (`L-8B81B02C`, with the sentence it states for the plane), the
/// developer portals of an account (`L-F8BD84D3`), the subnets of a VERSION 2 VPC link
/// (`L-668C9B28`), the payload size of ONE WebSocket message (`L-FD0EB744`, published in
/// kilobytes), the account's REQUEST RATE (`L-8A5B8E43`), the PRIVATE APIs of a Region
/// (`L-A966AB5C`, published as NOT adjustable) and the ProductPages of ONE PortalProduct
/// (`L-154598D1`), each with the sentence and the default it states for the plane, and the
/// subnets of a V2 VPC link are published with the sentence it states for that plane. It
/// states three more such bindings: the CUSTOM DOMAIN NAMES of an account are the quota
/// published under `L-A93447B8` (counted, at the default it states, and ADJUSTABLE as it
/// states that code is), the usage plans of ONE API KEY the quota published under
/// `L-985EB478` (ADJUSTABLE, at the default it states), and the result size of an AWS
/// Lambda AUTHORIZER the quota published under `L-20859C74` (in kilobytes, at the default
/// it states and as NOT adjustable).
///
/// That listing states, for nine further codes whose quota it names no plane for, the
/// ADJUSTABILITY the code is published with: `L-E8693075` is published as ADJUSTABLE, and
/// `L-3A613F94`, `L-45CC0E8B`, `L-60AC41CD`, `L-85120D8E`, `L-CDF5615A`, `L-E1465507`,
/// `L-E9EEB922` and `L-FB4F0270` as NOT adjustable. Each of those rows below carries that
/// member for its OWN code: adjustability is a member of the row the code publishes, so the
/// code's sourced member holds whichever plane the row carries, and the row is replaced the
/// moment that plane can be sourced.
///
/// API Gateway publishes the sentence of a COUNTED plane in the `The maximum number of …`
/// form around that plane's own phrase (the planes it minted later, the account's API keys
/// and client certificates, its request rate, and the Regional and private APIs of a
/// Region), and the sentence of a MEASURED plane — a size, a length or a timeout — as a
/// phrase of the quota's own; a row whose own published phrase nothing available here
/// states carries no sentence rather than one worded here.
///
/// The codes this listing states no quota for keep the row they have carried, as the module
/// header states: `L-01C8A9E0`, the code the Regional-API plane below vacated, carries the
/// HTTP-API authorizer count, and `L-65B5C802`, the code the usage-plans-per-API-key
/// binding vacated, carries the stage-variable NAME length that binding displaced, at the
/// adjustability its own code is published with. The planes left with no code of their own
/// — the per-API request validators and tag planes the sourced bindings above displaced,
/// the Region's private-API count the `L-A966AB5C` binding shows is the same plane as its
/// own, the per-API integration count, the WebSocket frame size and the Region's WebSocket
/// API count the two bindings above displaced, and the per-Region API-key count the
/// recorded listing shows is the same plane as `L-1D180A63`'s — are published under no row,
/// since minting a code for them would assert an identity AWS never assigned.
pub(super) fn apigateway_quotas() -> Vec<QuotaRow> {
    vec![
        // The quota this code publishes is one nothing available here names, so the row
        // carries the plane it has carried: the HTTP-API authorizer count, which the
        // sourced Regional-API binding below displaced. It is not a claim that AWS
        // publishes that plane under this code — see the module header — and it is
        // replaced the moment that quota can be sourced.
        quota("Authorizers per HTTP API", 10.0).code("L-01C8A9E0"),
        quota("Edge-optimized APIs per account", 120.0).code("L-05295E0B"),
        // The ProductPages ONE PortalProduct may carry, which the recorded listing
        // publishes under THIS code, at its published default and with the sentence it
        // states for the plane. The Region's private APIs this code had carried are the
        // plane that listing publishes under `L-A966AB5C` below, so this catalog publishes
        // no second row for them.
        quota("ProductPages per PortalProduct", 40.0)
            .code("L-154598D1")
            .describe(&maximum_number_phrase("ProductPages per PortalProduct")),
        // The account's API-key plane, which the recorded listing publishes under THIS
        // code and as NOT adjustable; its limit is API Gateway's published default for
        // the API keys of an account in a Region.
        quota("API keys", 10_000.0)
            .code("L-1D180A63")
            .fixed()
            .describe(&maximum_number_phrase(
                "API keys that you can create in this account in the current region",
            )),
        // The result an AWS Lambda AUTHORIZER may return, which the recorded listing
        // publishes under THIS code, in kilobytes, at its published default and as NOT
        // adjustable. The Region's WebSocket APIs this code had carried name no code that
        // listing states, so this catalog publishes no row for them (see the module
        // header).
        quota("AWS Lambda authorizer result size", 8.0)
            .code("L-20859C74")
            .unit("Kilobytes")
            .fixed(),
        quota("Resources per API", 300.0).code("L-24E7E662"),
        quota("Stages per API", 10.0).code("L-379E48B0"),
        quota("Routes per HTTP API", 300.0).code("L-3A613F94").fixed(),
        quota("Integrations per HTTP API", 300.0)
            .code("L-45CC0E8B")
            .fixed(),
        // The size of ONE request's payload, which the recorded listing publishes under
        // THIS code, in megabytes, as not adjustable and with the sentence it states for
        // the plane — a phrase of the quota's own rather than a counted-plane voice.
        quota("API Payload Size", 10.0)
            .code("L-46624B39")
            .unit("Megabytes")
            .fixed()
            .describe("Maximum payload size for non WebSocket API."),
        quota("Domain name access associations", 100.0)
            .code("L-4D98A8A5")
            .describe(
                "The maximum number of domain name access associations that you can create \
                 in this account in the current region",
            ),
        // The length a method's ARN may reach, which the recorded listing publishes under
        // THIS code, in bytes and as not adjustable. The per-Region API-key count this
        // code had carried is the plane that listing publishes under `L-1D180A63` above,
        // so this catalog publishes no second row for it.
        quota("Method ARN Length", 1600.0)
            .code("L-5244589D")
            .unit("Bytes")
            .fixed()
            .describe("ARN length of a method with authorization"),
        quota("Client certificates per account per Region", 60.0).code("L-608BDCD4"),
        quota("Usage plans per account per Region", 300.0)
            .code("L-60AC41CD")
            .fixed(),
        // The length a stage variable's NAME may reach, the plane the usage-plans-per-key
        // binding below displaced onto the code it vacated, at the adjustability the
        // recorded listing states for THIS code. It is not a claim that AWS publishes that
        // plane under this code — see the module header.
        quota("Stage Variable Name Length", 64.0).code("L-65B5C802"),
        // The subnets a VERSION 2 VPC link may reach, which the recorded listing publishes
        // under THIS code at its published default. The per-Region custom-domain-name count
        // this code had carried names no code that listing states, so this catalog
        // publishes no row for it (see the module header).
        quota("Subnets per VPC link(V2)", 10.0)
            .code("L-668C9B28")
            .describe(&maximum_number_phrase(
                "subnets per V2 VPC link in this account in the current Region",
            )),
        quota("Base path mappings per domain name", 200.0).code("L-68B79FF0"),
        // The developer-portal planes, published as NOT adjustable: the products of an
        // account's portals, and the custom domain names ONE portal may carry.
        quota("PortalProducts per account", 500.0)
            .code("L-7D4D47CD")
            .fixed()
            .describe(&maximum_number_phrase("PortalProducts per account")),
        // The account's client certificates, which the recorded listing publishes under
        // THIS code at its published default and with the sentence it states for the plane.
        quota("Client certificates", 60.0)
            .code("L-824C9E42")
            .describe(&maximum_number_phrase(
                "certificates that you can associate with this account in the current \
                 region",
            )),
        quota("Models per API", 300.0).code("L-85120D8E").fixed(),
        // The account's REQUEST RATE, which the recorded listing publishes under THIS code,
        // at its published default and with the sentence it states for the plane. The
        // per-API request validators this code had carried name no code that listing
        // states, so this catalog publishes no row for them (see the module header).
        quota("Throttle rate", 10_000.0)
            .code("L-8A5B8E43")
            .describe(&maximum_number_phrase(
                "requests per second that your APIs can receive in this account in the \
                 current region",
            )),
        // The size a RESOURCE POLICY may reach, which the recorded listing publishes under
        // THIS code, at the bytes its name states and with the sentence it states for the
        // plane. The account-level request rate this code had carried is the plane that
        // listing publishes under `L-8A5B8E43` above, so this catalog publishes no second
        // row for it.
        quota("Maximum resource policy size in bytes", 8192.0)
            .code("L-8B81B02C")
            .describe(
                "The maximum resource policy size in bytes you can have in this account in \
                 the current region.",
            ),
        quota("Throttle burst rate", 5000.0).code("L-8C2F9A1D").fixed(),
        quota("Integration timeout", 29_000.0)
            .code("L-8E6A5A87")
            .unit("Milliseconds")
            .fixed(),
        // The authorizers ONE developer portal may carry, which the recorded listing
        // publishes under THIS code: a count, at the portal planes' adjustability. The
        // resource-policy size this code had carried is left with no code of its own, so
        // this catalog publishes no row for it (see the module header).
        quota("Maximum Authorizers per Portal", 1.0)
            .code("L-8F8AAAFE")
            .fixed()
            .describe(&maximum_number_phrase("authorizer per portal")),
        quota("Stage variables per stage", 100.0)
            .code("L-95BA6EA5")
            .fixed()
            .describe("Stage variables per stage"),
        // The usage plans ONE API KEY may be attached to, which the recorded listing
        // publishes under THIS code, at its published default and as adjustable.
        quota("Usage plans per API key", 10.0).code("L-985EB478"),
        quota("Mapping template size", 300.0)
            .code("L-9C147DE4")
            .unit("Kilobytes")
            .fixed(),
        quota("WebSocket new connections rate", 500.0)
            .code("L-9ED1E49A")
            .period(1, "SECOND")
            .describe(
                "New connections per second per account (across all WebSocket APIs) per \
                 region",
            ),
        quota("WebSocket messages per second", 500.0)
            .code("L-A4C7274F")
            .period(1, "SECOND"),
        quota("WebSocket connection duration", 7200.0)
            .code("L-A6CCE716")
            .unit("Seconds")
            .fixed(),
        quota("WebSocket idle connection timeout", 600.0)
            .code("L-A7033131")
            .unit("Seconds")
            .fixed(),
        // The CUSTOM DOMAIN NAMES of an account, which the recorded listing publishes under
        // THIS code: a count, at its published default and at the adjustability that listing
        // states for the code. The WebSocket frame size this code had carried names no code
        // that listing states, so this catalog publishes no row for it (see the module
        // header).
        quota("Custom Domain Names", 120.0).code("L-A93447B8"),
        // The PRIVATE APIs of a Region, which the recorded listing publishes under THIS
        // code, at its published default, as NOT adjustable and with the sentence it states
        // for the plane. The per-API tag plane this code had carried names no code that
        // listing states, so this catalog publishes no row for it (see the module header).
        quota("Private APIs", 600.0)
            .code("L-A966AB5C")
            .fixed()
            .describe(&maximum_number_phrase(
                "private APIs that you can create in this account in the current region",
            )),
        quota("Routes per WebSocket API", 300.0).code("L-A9DBC573"),
        // The Regional APIs of a Region, which the recorded listing publishes under THIS
        // code, at its published default and as NOT adjustable.
        quota("Regional APIs", 600.0)
            .code("L-AA0FF27B")
            .fixed()
            .describe(&maximum_number_phrase(
                "regional APIs that you can create in this account in the current region",
            )),
        quota("Stage Variable Value Length", 512.0)
            .code("L-B2CF62DC")
            .fixed()
            .describe("Length, in characters, of the value in a stage variable"),
        quota("Maximum Custom Domain Names per Portal", 1.0)
            .code("L-B4D69DB7")
            .fixed()
            .describe(&maximum_number_phrase(
                "custom domain names per portal",
            )),
        quota("Tags per API stage", 50.0).code("L-B97207D0").fixed(),
        quota("Payload size", 10.0)
            .code("L-CAEF46D2")
            .unit("Megabytes")
            .fixed(),
        quota("Total combined size of all header values", 10_240.0)
            .code("L-CC2525B6")
            .unit("Bytes")
            .fixed(),
        quota("VPC links per account per Region for HTTP APIs", 10.0)
            .code("L-CDF5615A")
            .fixed(),
        quota("Gateway responses per API", 20.0)
            .code("L-E11F7D5D")
            .fixed(),
        quota("Documentation versions per API", 200.0)
            .code("L-E1465507")
            .fixed(),
        // The longest an integration may take to answer, which the recorded listing
        // publishes under THIS code, in milliseconds and with the sentence it states for
        // the plane, which names the API types the limit may be raised for.
        quota("Maximum integration timeout in milliseconds", 29_000.0)
            .code("L-E5AE38E3")
            .unit("Milliseconds")
            .describe(
                "The maximum integration timeout (in milliseconds) allowed for your \
                 account in the current region. This limit can only be increased for \
                 Regional and private APIs.",
            ),
        quota("Iterations in a mapping template loop", 1000.0).code("L-E8693075"),
        quota("Rate of API management requests", 10.0)
            .code("L-E9EEB922")
            .period(1, "SECOND")
            .fixed(),
        quota("Maximum Logo Size", 200.0)
            .code("L-F8A34CAF")
            .unit("Kilobytes")
            .fixed()
            .describe("The maximum size of a logo"),
        // The developer PORTALS of an account, which the recorded listing publishes under
        // THIS code at its published default. The per-API integration count this code had
        // carried names no code that listing states, so this catalog publishes no row for
        // it.
        quota("Portals per account", 15.0)
            .code("L-F8BD84D3")
            .describe(&maximum_number_phrase("Portals per account")),
        quota("Authorizers per WebSocket API", 10.0)
            .code("L-FB4F0270")
            .fixed(),
        // The payload size of ONE WebSocket message, which the recorded listing publishes
        // under THIS code, in kilobytes and as not adjustable.
        quota("WebSocket message payload size", 128.0)
            .code("L-FD0EB744")
            .unit("Kilobytes")
            .fixed()
            .describe("Maximum WebSocket message payload size."),
    ]
}

/// The `AWS/Usage` display name AWS AppConfig publishes its resource counts under, which
/// is the `Service` dimension of every metered AppConfig quota.
const APPCONFIG_USAGE_SERVICE: &str = "AWS AppConfig";

/// One AWS AppConfig RESOURCE plane: the count of one resource type an account may hold.
///
/// AppConfig publishes a row of this class per resource type it counts, and every member
/// but the type's own name and the limit is the same across the class — the window is one
/// HOUR and the usage metric is that type's `AWS/Usage` `ResourceCount` under the service's
/// display name — so one constructor fills them and two rows of the class cannot drift
/// apart.
///
/// The `Resource` dimension is the series AppConfig meters the plane by, which is the
/// resource TYPE for a plane counted for the account and the plane's own
/// `<ResourcesPerParent>` name for a plane counted per parent resource.
///
/// SOURCE: the recorded default-quota listing of `appconfig`, which publishes the
/// deployment-strategy plane with that window and with the `ResourceCount` metric of the
/// `DeploymentStrategy` resource and the applications plane with that of the `Application`
/// resource, publishes the configuration profiles of an application under the
/// `ConfigurationProfilesPerApplication` series, and publishes the plane's name without a
/// per-Region suffix.
fn appconfig_resource_plane(code: &str, name: &str, limit: f64, resource: &str) -> QuotaRow {
    quota(name, limit)
        .code(code)
        .period(1, "HOUR")
        .metric(usage_metric(
            APPCONFIG_USAGE_SERVICE,
            &[
                ("Class", "None"),
                ("Resource", resource),
                ("Type", "Resource"),
            ],
        ))
}

/// AWS AppConfig's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `appconfig` service code (the
/// "AWS AppConfig quotas" table of the AWS AppConfig User Guide), whose quota names
/// are published in the "Maximum number of …" form the rows below carry, and the recorded
/// default-quota listing of that code for the resource planes' window and usage metric
/// ([`appconfig_resource_plane`]), for the experiment-definition limit, for the
/// deployment-strategy plane's published name, and for WHICH resource each plane counts
/// and at what limit: the configuration profiles of an application are published under
/// `L-FA210A1F`, with that plane's own `ResourceCount` series and the sentence AppConfig
/// publishes for the plane, the applications of the account under `L-EEB0151E`, the
/// environments of an application under `L-A52E46BE`, at the limit that listing states for
/// it, and the size limit of ONE deployment under `L-A5FC0339`, at the limit it states for
/// that plane.
///
/// AppConfig publishes a SENTENCE for every row of this catalog, and words it for the
/// quota's own plane: the resource planes are described by what the resource they count
/// IS, as `L-FA210A1F`'s sentence describes a configuration profile, and the planes with a
/// numeric ceiling — the treatments of one experiment definition, the size of a hosted
/// configuration version and the size of one deployment — state that ceiling. The sentence
/// each row carries below is the one the recorded listing of this service code states for
/// that row, which is why no row of this catalog is published without one.
///
/// A sentence is published WHOLE: where AppConfig closes one with the guidance clauses that
/// state what an increase is approved up to, or how to stay inside the limit (the
/// treatments plane and the hosted-configuration size below, and the configuration-profile
/// plane), those clauses are part of the sentence the row publishes rather than a tail that
/// stops at the first full stop.
pub(super) fn appconfig_quotas() -> Vec<QuotaRow> {
    vec![
        quota("Maximum number of treatments per experiment", 5.0)
            .code("L-08D2C632")
            .describe(
                "The maximum number of treatments in a single experiment definition, \
                 excluding the control. The current maximum approval limit is 50 \
                 treatments per experiment. Using fewer treatments maximizes statistical \
                 power. Limit increase requests will be automatically approved for values \
                 less than or equal to 15.",
            ),
        quota(
            "Configuration size limit in AWS AppConfig hosted configuration store",
            2048.0,
        )
        .code("L-48F9B951")
        .unit("Kilobytes")
        .describe(
            "The current maximum approval limit of a hosted configuration is 4,000 \
             Kilobytes per version. There is no additional cost to use hosted \
             configurations. To reduce configuration size, remove unnecessary \
             configuration data, or segment data across multiple configuration profiles.",
        ),
        // The environments of ONE application: a plane counted per parent resource, so
        // the series it is metered by is the plane's own rather than the bare type's.
        appconfig_resource_plane(
            "L-A52E46BE",
            "Maximum number of environments per application",
            20.0,
            "EnvironmentsPerApplication",
        )
        .describe(
            "For each application, you define one or more environments. An environment is \
             a logical deployment group of AWS AppConfig targets, such as applications in \
             a Beta or Production environment. You can also define environments for \
             application subcomponents such as the Web, Mobile and Back-end components for \
             your application.",
        ),
        // The size limit on ONE deployment, which the recorded listing publishes under
        // THIS code, at the limit it states for the plane and in the kilobytes the size
        // planes of this service are published in. The size limit of a configuration
        // store this service does not host, which this code had carried, is left with no
        // code of its own and so is published under no row.
        quota("Deployment size limit", 2048.0)
            .code("L-A5FC0339")
            .unit("Kilobytes")
            .describe(
                "The current maximum approval limit of an AWS AppConfig deployment is \
                 4,000 Kilobytes per deployment.",
            ),
        quota("Maximum number of experiment definitions per application", 50.0)
            .code("L-B858C085")
            .describe(
                "An experiment definition configures A/B testing for a feature flag \
                 within an application.",
            ),
        appconfig_resource_plane(
            "L-EEB0151E",
            "Maximum number of applications",
            100.0,
            "Application",
        )
        .describe(
            "An application in AWS AppConfig is a logical unit of code that provides \
             capabilities for your customers. For example, an application can be a \
             microservice that runs on Amazon EC2 instances, a mobile application \
             installed by your users, a serverless application using Amazon API Gateway \
             and AWS Lambda, or any system you run on behalf of others.",
        ),
        appconfig_resource_plane(
            "L-F59D302B",
            "Maximum number of deployment strategies",
            20.0,
            "DeploymentStrategy",
        )
        .describe(
            "A deployment strategy defines how configuration deploys, or rolls out, \
             across a collection of instances within a specific application environment.",
        ),
        appconfig_resource_plane(
            "L-FA210A1F",
            "Maximum number of configuration profiles per application",
            100.0,
            "ConfigurationProfilesPerApplication",
        )
        .describe(
            "A configuration profile contains metadata about a particular set of \
             configuration data used by your application. To reduce the number of \
             configuration profiles required per application, split configuration \
             profiles across multiple applications. Limit increase requests will be \
             automatically approved for values less than or equal to 500.",
        ),
    ]
}

/// One Application Auto Scaling SCALABLE-TARGET quota: the scalable targets an account
/// may register for the resources of ONE scalable service.
///
/// Application Auto Scaling publishes a row of this class per scalable service, and every
/// member but that service's own name, the NAMESPACE its resources are registered under
/// and the limit is the same across the class — the `QuotaName` names the service the
/// targets belong to and the `Description` is the sentence the class is published with,
/// which names that row's own namespace and then states what a scalable target is — so one
/// constructor fills them and two rows of the class cannot drift apart.
///
/// SOURCE: the recorded default-quota listing of `application-autoscaling` for that
/// sentence and for the namespace each row it states one for names, which is the scalable
/// service's own name except where AWS publishes the namespace under a different one.
fn scalable_targets(code: &str, scaled_service: &str, namespace: &str, targets: f64) -> QuotaRow {
    quota(format!("Scalable targets for {scaled_service}"), targets)
        .code(code)
        .describe(&format!(
            "The maximum number of scalable targets that you can register for the \
             {namespace} namespace in this account in the current Region. A scalable \
             target identifies the resource that Application Auto Scaling can scale."
        ))
}

/// The sentence Application Auto Scaling publishes for a PER-TARGET plane — the policies,
/// scheduled actions or step adjustments one target or policy may carry: the counted-plane
/// form around that plane's own phrase, closed with a full stop.
///
/// SOURCE: the recorded default-quota listing of `application-autoscaling`, which
/// publishes the per-target scaling-policy plane's sentence in exactly this form.
fn per_target_phrase(counted: &str) -> String {
    format!("The maximum number of {counted}.")
}

/// Application Auto Scaling's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `application-autoscaling`
/// service code. Application Auto Scaling publishes one scalable-target quota per
/// SCALABLE SERVICE (the service whose resources it scales) beside the per-target
/// policy and scheduled-action quotas, which is why the rows are named for the
/// services rather than for a resource type.
///
/// The recorded default-quota listing of that code states which service's targets the codes
/// it names publish: `L-A2AD6458` Lambda, `L-1AAF0700` SageMaker, `L-4A11ECEB` the custom
/// resources of the custom resource namespace, `L-60E4E5E2` Amazon ElastiCache (whose
/// targets are registered under the ElastiCache namespace), `L-799ACCDF` Amazon Keyspaces
/// (whose namespace AWS publishes as Cassandra and which carries the class's higher limit),
/// `L-800F6F7B` RDS, `L-1A11EB4B` Amazon MSK (whose targets are registered under the Kafka
/// namespace), `L-8998F403` AppStream and `L-D75CA9D2` EMR (whose namespace AWS publishes
/// as Elastic MapReduce (EMR) and which it publishes as adjustable); the limits it states
/// for the ECS plane (`L-782A3EE2`) and the DynamoDB plane (`L-A1D42901`), each above the
/// class's own; that the per-target scheduled-action plane is the NOT-adjustable row
/// published under `L-95848B5F`; and that the step adjustments of a step scaling policy are
/// published under `L-9C25247C`. The scalable service the remaining codes of the class
/// publish is not stated there, so those rows carry a service the listing binds to no other
/// code, and its name is the namespace their sentence names.
pub(super) fn application_autoscaling_quotas() -> Vec<QuotaRow> {
    vec![
        scalable_targets("L-17D5F681", "Comprehend", "Comprehend", 500.0),
        // The Amazon MSK plane, named for that service as AWS names it and described for
        // the Kafka namespace its targets are registered under.
        scalable_targets("L-1A11EB4B", "Amazon MSK", "Kafka", 500.0),
        scalable_targets("L-1AAF0700", "SageMaker", "SageMaker", 500.0),
        scalable_targets("L-297D9EC9", "EC2", "EC2", 500.0),
        // The custom resources an account may register, which AWS publishes in the plural
        // and whose namespace it names in the singular.
        scalable_targets("L-4A11ECEB", "custom resources", "custom resource", 500.0),
        // The ElastiCache plane, named for that service as AWS names it — with the Amazon
        // prefix — and described for the namespace its targets are registered under, which
        // AWS publishes without it.
        scalable_targets("L-60E4E5E2", "Amazon ElastiCache", "ElastiCache", 500.0),
        // The two planes AWS publishes above the class's limit, each at the limit the
        // recorded listing states for its own code.
        scalable_targets("L-782A3EE2", "ECS", "ECS", 3000.0),
        // The Amazon Keyspaces plane, the one row of the class AWS publishes a higher
        // limit for, named for that service as AWS names it and described for the
        // Cassandra namespace its targets are registered under.
        scalable_targets("L-799ACCDF", "Amazon Keyspaces", "Cassandra", 1500.0),
        scalable_targets("L-800F6F7B", "RDS", "RDS", 500.0),
        scalable_targets("L-8998F403", "AppStream", "AppStream", 500.0),
        scalable_targets("L-A1D42901", "DynamoDB", "DynamoDB", 5000.0),
        scalable_targets("L-A2AD6458", "Lambda", "Lambda", 500.0),
        scalable_targets("L-D75CA9D2", "EMR", "Elastic MapReduce (EMR)", 500.0),
        // The step adjustments of ONE step scaling policy, which the recorded listing
        // publishes under `L-9C25247C` at its published default.
        quota("Step adjustments per step scaling policy", 20.0)
            .code("L-9C25247C")
            .describe(&per_target_phrase(
                "step adjustments per step scaling policy",
            )),
        // The per-target planes AWS publishes as not adjustable.
        quota("Scaling policies per scalable target", 50.0)
            .code("L-B395C81B")
            .fixed()
            .describe(&per_target_phrase("scaling policies per scalable target")),
        quota("Scheduled actions per scalable target", 200.0)
            .code("L-95848B5F")
            .fixed()
            .describe(&per_target_phrase("scheduled actions per scalable target")),
    ]
}

/// One App Mesh plane.
///
/// App Mesh publishes a sentence for every row, and across this service the sentence is
/// one form — `Number of <the plane the row counts>` — so one constructor fills the name
/// and the sentence from the plane and two rows of the class cannot drift apart. The
/// counted phrase is passed beside the name because App Mesh publishes it in the sentence
/// in a voice of its own (the Envoy planes are published as CONCURRENTLY connected
/// processes), lower case where the name starts a title.
///
/// SOURCE: the recorded default-quota listing of `appmesh`, which publishes every one of
/// its eleven rows with exactly that sentence around that row's own counted phrase.
fn appmesh_plane(code: &str, plane: &str, counted: &str, limit: f64) -> QuotaRow {
    quota(plane, limit)
        .code(code)
        .describe(&format!("Number of {counted}"))
}

/// AWS App Mesh's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `appmesh` service code (the
/// "App Mesh service quotas" table of the AWS App Mesh User Guide), and the recorded
/// default-quota listing of that code for which `QuotaCode` publishes which plane: the
/// weighted-target plane of a route is the NOT-adjustable row published under
/// `L-AE1D9567`, and the virtual-gateway plane of a mesh is the row published under
/// `L-87E74146`.
pub(super) fn appmesh_quotas() -> Vec<QuotaRow> {
    vec![
        appmesh_plane(
            "L-33E8F9C9",
            "Connected Envoy processes per virtual gateway",
            "concurrently connected Envoy processes per virtual gateway",
            50.0,
        ),
        appmesh_plane(
            "L-50F6C35A",
            "Virtual routers per mesh",
            "virtual routers per mesh",
            200.0,
        ),
        appmesh_plane(
            "L-606A910B",
            "Connected Envoy processes per virtual node",
            "concurrently connected Envoy processes per virtual node",
            50.0,
        ),
        // The backend plane of a virtual node, which AWS publishes as fixed.
        appmesh_plane(
            "L-8775AB18",
            "Backends per virtual node",
            "backends per virtual node",
            50.0,
        )
        .fixed(),
        appmesh_plane(
            "L-87E74146",
            "Virtual gateways per mesh",
            "virtual gateways per mesh",
            3.0,
        ),
        appmesh_plane("L-AC861A39", "Meshes per account", "meshes per account", 15.0),
        // The weighted-target plane of a route, which AWS publishes as fixed.
        appmesh_plane(
            "L-AE1D9567",
            "Weighted targets per route",
            "weighted targets per route",
            10.0,
        )
        .fixed(),
        appmesh_plane(
            "L-BB90B7FF",
            "Routes per virtual router",
            "routes per virtual router",
            50.0,
        ),
        appmesh_plane(
            "L-DA7495A7",
            "Virtual services per mesh",
            "virtual services per mesh",
            200.0,
        ),
        appmesh_plane(
            "L-E043DFB4",
            "Virtual nodes per mesh",
            "virtual nodes per mesh",
            200.0,
        ),
        appmesh_plane(
            "L-F6F26D09",
            "Gateway routes per virtual gateway",
            "gateway routes per virtual gateway",
            10.0,
        ),
    ]
}

/// One AWS App Runner RESOURCE plane: the resources of one type an account may create.
///
/// App Runner names a row of this class for the resource type itself and publishes its
/// sentence in one form — the maximum number of them you may CREATE in this account in the
/// current Region — so one constructor fills the name and the sentence and two rows of the
/// class cannot drift apart. A CONFIGURATION one service may share with another closes
/// that sentence with the clause naming what is reused (`reused_as`), which is the only
/// way the rows of this class differ in text.
///
/// SOURCE: the recorded default-quota listing of `apprunner`, which publishes the
/// observability-configuration plane with exactly that sentence around that row's own
/// counted phrase, followed by that clause.
fn apprunner_plane(
    code: &str,
    plane: &str,
    counted: &str,
    limit: f64,
    reused_as: Option<&str>,
) -> QuotaRow {
    let reusable = match reused_as {
        Some(configuration) => {
            format!(" You can use a single {configuration} in multiple services.")
        }
        None => String::new(),
    };
    quota(plane, limit).code(code).describe(&format!(
        "The maximum number of {counted} that you can create in this account in the \
         current Region.{reusable}"
    ))
}

/// AWS App Runner's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `apprunner` service code (the
/// "App Runner service quotas" table of the AWS App Runner Developer Guide), whose
/// quota names are the resource names themselves, and the recorded default-quota listing
/// of that code for the sentence every row publishes ([`apprunner_plane`]) and for the
/// per-service voice of the VPC-ingress-connection row, which is published for a SINGLE
/// service rather than for the account.
pub(super) fn apprunner_quotas() -> Vec<QuotaRow> {
    vec![
        apprunner_plane(
            "L-1BDBAAB6",
            "Connections",
            "connections",
            10.0,
            Some("connection"),
        ),
        apprunner_plane(
            "L-1D8C5BDD",
            "Auto scaling configurations",
            "auto scaling configurations",
            10.0,
            Some("auto scaling configuration"),
        ),
        // AWS publishes the ingress connection allowance per VPC as fixed, and publishes
        // its sentence for a SINGLE service rather than for the account.
        quota("VPC ingress connections", 1.0)
            .code("L-4064914D")
            .fixed()
            .describe(
                "The maximum number of VPC Ingress Connections that you can create for a \
                 single Service.",
            ),
        apprunner_plane("L-69F96A0C", "Services", "services", 30.0, None),
        apprunner_plane(
            "L-A0B46A0C",
            "Observability configurations",
            "observability configurations",
            10.0,
            Some("observability configuration"),
        ),
        apprunner_plane(
            "L-F7ADEB8C",
            "VPC connectors",
            "VPC connectors",
            10.0,
            Some("VPC connector"),
        ),
    ]
}

/// The `AWS/Usage` display name Amazon Athena publishes its usage under, which is the
/// `Service` dimension of every metered Athena quota.
const ATHENA_USAGE_SERVICE: &str = "Athena";

/// The REPLENISHMENT RATE of the token bucket ONE of Athena's APIs is served from: a
/// per-second rate, metered by that API's `AWS/Usage` `CallCount` metric.
///
/// The row's `Description` is the sentence Athena publishes for that class: the call rate
/// the quota caps, and then how the token bucket behind it fills and how far it
/// accumulates, with the row's OWN API named in it — so one constructor fills it and no row
/// of the class carries another API's sentence.
///
/// SOURCE: the recorded default-quota listing of `athena`, which publishes every row of
/// this class over a one-second window, metered by the call count of the API the row
/// names, and with exactly that sentence.
fn athena_replenishment_rate(code: &str, rate: f64, api_name: &str) -> QuotaRow {
    quota(format!("Replenishment rate of {api_name} API calls"), rate)
        .code(code)
        .period(1, "SECOND")
        .metric(call_count_metric(ATHENA_USAGE_SERVICE, api_name))
        .describe(&format!(
            "Maximum call rate per second for {api_name} API in this account in the \
             current Region. For this API, the service adds tokens to your account at a \
             fixed rate. One token allows you to make one API call. You accumulate tokens \
             for an API up to a maximum of (Replenishment rate quota of the API * Burst \
             multiplier quota of the API)"
        ))
}

/// The BURST MULTIPLIER on the replenishment rate of ONE of Athena's APIs, which AWS
/// publishes as not adjustable.
///
/// The row's `Description` is the sentence Athena publishes for that class, which states
/// the multiplier's arithmetic against the rate quota and then what the burst is, with the
/// row's OWN API named in each of its three places — so one constructor fills it and no row
/// of the class carries another API's sentence.
///
/// SOURCE: the recorded default-quota listing of `athena`, which publishes the burst
/// multiplier of its `ListQueryExecutions` calls with exactly that sentence.
fn athena_burst_multiplier(code: &str, burst: f64, api_name: &str) -> QuotaRow {
    quota(format!("Burst multiplier quota for {api_name} API"), burst)
        .code(code)
        .fixed()
        .describe(&format!(
            "Multiplier factor to scale burst capacity for {api_name} API based on the \
             rate quota (Burst = Rate * BurstMultiplierQuota). {api_name} Burst is the \
             maximum number of {api_name} API tokens you can accumulate in the account \
             in the region"
        ))
}

/// The pair of quotas Athena publishes for the calls of ONE of its APIs: the
/// [`athena_replenishment_rate`] of the token bucket those calls are served from and the
/// [`athena_burst_multiplier`] on it.
///
/// The two rows of an API are published under codes of their own, so an API whose pair the
/// recorded listing splits across the catalog — one of its two codes publishing another
/// quota entirely — is built from the two row constructors rather than from this one.
fn athena_api_call_rate(
    replenishment_code: &str,
    rate: f64,
    burst_code: &str,
    burst: f64,
    api_name: &str,
) -> [QuotaRow; 2] {
    [
        athena_replenishment_rate(replenishment_code, rate, api_name),
        athena_burst_multiplier(burst_code, burst, api_name),
    ]
}

/// Amazon Athena's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `athena` service code (the
/// "Service Quotas" page of the Amazon Athena User Guide): the query quotas, plus the API
/// call-rate pair every throttled Athena API publishes.
///
/// The recorded default-quota listing of that code states, for the rows it names: the
/// burst multiplier on `CreateNamedQuery` calls is the row published under `L-7A12A1E6`
/// and its multiplier is four; the burst multiplier on `GetQueryResults` calls is the row
/// published under `L-3702C1C1` and its multiplier is five; the burst multiplier on
/// `DeleteNamedQuery` calls is the row published under `L-136E993A` and the one on
/// `GetNamedQuery` calls the row published under `L-CC64F7CE`, each at a multiplier of
/// four; the active-DDL-query plane is published over a ONE-SECOND window and metered by
/// the DDL class of the service's active-query count, SUMMED over that window; the query
/// timeouts and the active-DML-query plane are published as NOT adjustable; and two of the
/// API pairs are published the other way round from the class default — the replenishment
/// rate NOT adjustable, or the burst multiplier beside it adjustable.
///
/// That listing also states the quota published under five codes this catalog had bound to
/// a row of the per-API class: the WORKGROUP plane of an account is the row published under
/// `L-FD9D80C2`, at the limit it states for it, with the sentence it states for the plane
/// and metered by the `AWS/Usage` `ResourceCount` of the service's `WorkGroup` resource
/// over no window of its own; the replenishment rate of `ListNamedQueries` calls is the row
/// published under `L-82E47245`, at the rate it states for it; the replenishment rate of
/// `CreateNamedQuery` calls is the row published under `L-76AFE6F2`; and the burst
/// multiplier on `BatchGetNamedQuery` calls is the row published under `L-AC64E3A0`.
///
/// It states two more such bindings, and one code this catalog published no row for at all:
/// the replenishment rate of `StartQueryExecution` calls is the row published under
/// `L-4FF11DD3`, at the rate it states for that code and over the class's window and series;
/// the ON-DEMAND DPUs of an account are the quota published under `L-E20AD6B8`, at the
/// default it states for it and over no window of its own; and `L-B13EED8E` is a code this
/// catalog has to publish a row under, since a code AWS publishes that resolves to nothing
/// makes a quota that exists look nonexistent, and the row it publishes carries a window and
/// a usage metric.
///
/// The codes this listing states no quota for keep the row they have carried, as the module
/// header states: `L-5A8D5237`, `L-722F8D5C`, `L-D0D8C912`, `L-076245C0`, `L-E80DC288` and
/// `L-B13EED8E`, the codes the bindings above vacated or left to fill, carry the DML query
/// timeout, the `GetWorkGroup` burst multiplier, the `GetQueryExecution` replenishment rate,
/// the `DeleteNamedQuery` replenishment rate, the Region's DATA CATALOG count and the
/// `ListQueryExecutions` replenishment rate those bindings displaced — the rate under
/// `L-B13EED8E`, whose row that listing states carries a window and a metric, and the count
/// under `L-E80DC288`, whose row it states carries neither — each at the limit its own code
/// has carried, since the limit a code publishes is a member of its row rather than of the
/// API the row names. Three planes
/// are left with no code of their own and so are published under NO row rather than under a
/// minted code: the `StopQueryExecution` burst multiplier (the code it had carried is the
/// workgroup plane's, as that listing states), the `BatchGetQueryExecution` burst multiplier
/// (the code it had carried is the `BatchGetNamedQuery` multiplier's) and the
/// `BatchGetNamedQuery` replenishment rate, whose own code that listing does not state.
pub(super) fn athena_quotas() -> Vec<QuotaRow> {
    let mut quotas = vec![
        quota("Active DML queries", 20.0).code("L-56A94400").fixed(),
        quota("DDL query timeout", 600.0)
            .code("L-0F303755")
            .unit("Minutes")
            .fixed(),
        // The quota THIS code publishes is one nothing available here names — the recorded
        // listing publishes the DeleteNamedQuery burst multiplier under the code the DML
        // query timeout had carried — so the row carries that displaced plane, marked as
        // the module header says such a row is: not a claim about AWS, and replaced the
        // moment the quota this code publishes can be sourced.
        quota("DML query timeout", 30.0)
            .code("L-5A8D5237")
            .unit("Minutes")
            .fixed(),
        // The active-DDL-query plane: a count published over a one-second window and
        // metered by the DDL class of the service's active-query count, which the
        // recorded listing publishes as the SUM over that window rather than as the
        // largest count seen in it.
        quota("Active DDL queries", 20.0)
            .code("L-3CE0BBA0")
            .period(1, "SECOND")
            .metric(aws_usage_metric(
                "ResourceCount",
                "Sum",
                ATHENA_USAGE_SERVICE,
                &[
                    ("Class", "DDL"),
                    ("Resource", "ActiveQueryCount"),
                    ("Type", "Resource"),
                ],
            ))
            .describe(
                "The number of active DDL queries. DDL queries include CREATE TABLE and \
                 ALTER TABLE ADD PARTITION queries.",
            ),
        quota("Prepared statements per workgroup", 1000.0).code("L-41075247"),
        quota("Named queries per workgroup", 1000.0).code("L-52EFA794"),
        // The ON-DEMAND DPUs of an account, which the recorded listing publishes under THIS
        // code, at its published default and over no window of its own. The
        // `ListQueryExecutions` rate this code had carried is published under `L-B13EED8E`
        // below, the code this catalog had left without a row.
        quota("On-demand DPUs per account", 4.0).code("L-E20AD6B8"),
        // The DATA CATALOGS of a Region, the plane the sourced `StartQueryExecution`
        // binding below displaced, under the code that binding vacated. It is not a claim
        // that AWS publishes that plane under this code — see the module header.
        quota("Data catalogs per Region", 1000.0).code("L-E80DC288"),
    ];
    for pair in [
        // The replenishment rate of `CreateNamedQuery` calls, under the code the recorded
        // listing binds it to; the `DeleteNamedQuery` rate that binding displaced is
        // published under `L-076245C0`, the code it vacated.
        athena_api_call_rate("L-76AFE6F2", 5.0, "L-7A12A1E6", 4.0, "CreateNamedQuery"),
        // The two API pairs whose burst multiplier the recorded listing publishes at four
        // rather than at the class's two, under the codes it states for them.
        athena_api_call_rate("L-70FD91F7", 5.0, "L-CC64F7CE", 4.0, "GetNamedQuery"),
        athena_api_call_rate("L-076245C0", 5.0, "L-136E993A", 4.0, "DeleteNamedQuery"),
        // The one API pair whose burst multiplier the recorded listing publishes above
        // the class's two, under `L-3702C1C1`.
        athena_api_call_rate("L-07F4444F", 100.0, "L-3702C1C1", 5.0, "GetQueryResults"),
        // The `ListNamedQueries` pair, whose replenishment rate the recorded listing
        // publishes at the rate it states for that code.
        athena_api_call_rate("L-82E47245", 5.0, "L-D8C0E3AF", 2.0, "ListNamedQueries"),
        // The `ListQueryExecutions` pair: its rate under the code this catalog had
        // published no row at all for, which the recorded listing states publishes a row
        // carrying a window and a usage metric, and its multiplier under the code it has
        // been published under.
        athena_api_call_rate("L-B13EED8E", 20.0, "L-FE3693EE", 2.0, "ListQueryExecutions"),
    ] {
        quotas.extend(pair);
    }
    // The WORKGROUP plane of an account, under the code the recorded listing binds it to,
    // with the limit and the `ResourceCount` series it states for it, over no window of its
    // own. The `StopQueryExecution` burst multiplier this code had carried names no code
    // that listing states, so that API's replenishment rate is published on its own and the
    // multiplier under no row at all (see the module header).
    quotas.push(athena_replenishment_rate("L-FC5F6546", 20.0, "StopQueryExecution"));
    quotas.push(
        quota("Maximum number of workgroups per account", 1000.0)
            .code("L-FD9D80C2")
            .fixed()
            .describe("The maximum number of workgroups that can be created in an account.")
            .metric_without_period(usage_metric(
                ATHENA_USAGE_SERVICE,
                &[
                    ("Class", "None"),
                    ("Resource", "WorkGroup"),
                    ("Type", "Resource"),
                ],
            )),
    );
    // The APIs whose REPLENISHMENT rate the service publishes as not adjustable. The
    // `BatchGetQueryExecution` rate is published on its own: the recorded listing binds the
    // code this catalog had served that API's burst multiplier under to the
    // `BatchGetNamedQuery` multiplier below, and the multiplier it displaced names no code
    // that listing states, so it is published under no row rather than under a minted code
    // (see the module header). The `GetWorkGroup` burst multiplier is published under the
    // code that API's own multiplier vacated when the listing bound `L-CC64F7CE` to
    // GetNamedQuery's: the quota `L-722F8D5C` publishes is one nothing available here names,
    // so the row it has carried is what it carries.
    quotas.push(athena_replenishment_rate("L-A6257554", 20.0, "BatchGetQueryExecution").fixed());
    let [get_work_group_rate, get_work_group_burst] =
        athena_api_call_rate("L-C60BEAE0", 20.0, "L-722F8D5C", 2.0, "GetWorkGroup");
    quotas.push(get_work_group_rate.fixed());
    quotas.push(get_work_group_burst);
    // The burst multiplier on `BatchGetNamedQuery` calls, under the code the recorded
    // listing binds it to. That API's replenishment rate names no code the listing states,
    // so it is published under no row at all (see the module header) — as the
    // `StopQueryExecution` multiplier above is.
    quotas.push(athena_burst_multiplier("L-AC64E3A0", 2.0, "BatchGetNamedQuery"));
    // And the APIs whose BURST multiplier it publishes as adjustable.
    for [replenishment, burst] in [
        athena_api_call_rate("L-D0D8C912", 5.0, "L-9D86AA19", 2.0, "GetQueryExecution"),
        // The `StartQueryExecution` rate, under the code the recorded listing binds it to
        // and at the rate it states for that code.
        athena_api_call_rate("L-4FF11DD3", 100.0, "L-EFB619E3", 2.0, "StartQueryExecution"),
    ] {
        quotas.push(replenishment);
        quotas.push(burst.adjustable());
    }
    quotas
}

/// Amazon EC2 Auto Scaling's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `autoscaling` service code
/// (the "Quotas for Amazon EC2 Auto Scaling" table of its user guide). The group
/// count is the one quota CloudWatch publishes usage for, under the service's own
/// `AWS/Usage` dimension.
///
/// The recorded default-quota listing of that code states that the per-group SNS-topic
/// plane is the row published under `L-CEE5E714`, that it and the per-group
/// Classic-Load-Balancer and scheduled-action planes are published as NOT adjustable, and
/// that each row's sentence is the counted-plane form around the plane the row names,
/// which is how the rows it states one for are described. The two per-Region planes'
/// sentences are stated in neither that form nor any other form available here, so those
/// rows carry none rather than a sentence worded here.
pub(super) fn autoscaling_quotas() -> Vec<QuotaRow> {
    vec![
        // The per-group planes AWS publishes as fixed.
        quota("Target groups per Auto Scaling group", 50.0)
            .code("L-05CB8B12")
            .fixed()
            .describe(&maximum_number_phrase(
                "target groups per Auto Scaling group",
            )),
        quota("Lifecycle hooks per Auto Scaling group", 50.0)
            .code("L-1312BBBF")
            .fixed()
            .describe(&maximum_number_phrase(
                "lifecycle hooks per Auto Scaling group",
            )),
        quota("Launch configurations per region", 200.0)
            .code("L-6B80B8FA")
            .describe(&maximum_number_phrase(
                "launch configurations allowed for your AWS account",
            )),
        quota("Step adjustments per step scaling policy", 20.0)
            .code("L-6C2A2F6E")
            .fixed()
            .describe(&maximum_number_phrase(
                "step adjustments per step scaling policy",
            )),
        quota("Scaling policies per Auto Scaling group", 50.0)
            .code("L-72753F6F")
            .fixed()
            .describe(&maximum_number_phrase(
                "scaling policies per Auto Scaling group",
            )),
        quota("Auto Scaling groups per region", 500.0)
            .code("L-CDE20ADC")
            .metric(usage_metric(
                "AutoScaling",
                &[
                    ("Class", "None"),
                    ("Resource", "NumberOfAutoScalingGroup"),
                    ("Type", "Resource"),
                ],
            ))
            .describe(&maximum_number_phrase(
                "Auto Scaling groups allowed for your AWS account",
            )),
        quota("SNS topics per Auto Scaling group", 10.0)
            .code("L-CEE5E714")
            .fixed()
            .describe(&maximum_number_phrase(
                "SNS topics per Auto Scaling group",
            )),
        quota("Scheduled actions per Auto Scaling group", 125.0)
            .code("L-F0B00D71")
            .fixed()
            .describe(&maximum_number_phrase(
                "scheduled actions per Auto Scaling group",
            )),
        quota("Classic Load Balancers per Auto Scaling group", 50.0)
            .code("L-F786B2E5")
            .fixed()
            .describe(&maximum_number_phrase(
                "Classic Load Balancers per Auto Scaling group",
            )),
    ]
}

/// One AWS Backup plane.
///
/// Backup publishes a sentence for every row, and across this service the sentence is one
/// form — `Number of <the plane the row counts>` — so one constructor fills the name and
/// the sentence from the plane and two rows of the class cannot drift apart. The counted
/// phrase is passed beside the name because Backup publishes it in the sentence in a voice
/// of its own, lower case where the name starts a title.
///
/// SOURCE: the recorded default-quota listing of `backup`, which publishes the
/// report-plan framework plane and the per-vault recovery-point plane with exactly that
/// sentence around each row's own counted phrase.
fn backup_plane(code: &str, plane: &str, counted: &str, limit: f64) -> QuotaRow {
    quota(plane, limit)
        .code(code)
        .describe(&format!("Number of {counted}"))
}

/// One AWS Backup ACCOUNT plane: the resources of one type the account may hold in a
/// Region.
///
/// Backup publishes the NAME of a row of this class with a `per Region per account` suffix
/// and its SENTENCE in the account's own voice — `Number of <the plane it counts> in this
/// account in the current Region` — so ONE argument fills both, lower-cased where the name
/// starts a title, and the name and the sentence of a row of this class cannot drift apart.
/// It is the per-account class alone: a plane counted for a parent resource
/// ([`backup_plane`]) is published in the plain counted voice.
///
/// SOURCE: the recorded default-quota listing of `backup`, which publishes the frameworks,
/// the backup plans, the report plans and the framework controls of the account with
/// exactly that sentence around each row's own counted phrase.
fn backup_account_plane(code: &str, plane: &str, limit: f64) -> QuotaRow {
    let counted = {
        let mut characters = plane.chars();
        match characters.next() {
            Some(first) => first.to_lowercase().chain(characters).collect::<String>(),
            None => String::new(),
        }
    };
    quota(format!("{plane} per Region per account"), limit)
        .code(code)
        .describe(&format!(
            "Number of {counted} in this account in the current Region"
        ))
}

/// AWS Backup's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `backup` service code (the
/// "AWS Backup quotas" table of the AWS Backup Developer Guide), whose per-Region
/// quotas are published in the "… per Region per account" form the rows below carry.
///
/// The recorded default-quota listing of that code states which plane seven of those codes
/// publish — `L-C0A8C14B` the backup nest level (with the sentence it publishes for a
/// DEPTH rather than for a count), `L-FB1D55EC` the per-backup metadata tags (as NOT
/// adjustable), `L-9122A82F` the versions of a backup plan, `L-366B61FD` the concurrent
/// backup jobs of ONE resource, `L-B4021FB0` the framework controls of the account,
/// `L-7705D2CB` the backup vaults of the account and `L-FFD6444F` the concurrent backup
/// copies of one supported service (as NOT adjustable) — and the sentence the account
/// planes are published with ([`backup_account_plane`]). The plane the remaining codes
/// publish is not stated there, so those rows keep the plane they have carried.
pub(super) fn backup_quotas() -> Vec<QuotaRow> {
    vec![
        // The backup jobs that may run at once against ONE resource, which the recorded
        // listing publishes under this code at its published default and as fixed.
        backup_plane(
            "L-366B61FD",
            "Concurrent backup jobs per resource",
            "concurrent backup jobs per resource",
            1.0,
        )
        .fixed(),
        backup_plane(
            "L-514878B6",
            "Recovery points per backup vault",
            "recovery points per backup vault",
            1_000_000.0,
        ),
        // The backup vaults of the account, which the recorded listing publishes under
        // this code at its published default.
        backup_account_plane("L-7705D2CB", "Backup vaults", 300.0),
        backup_plane(
            "L-9122A82F",
            "Versions per backup plan",
            "versions per backup plan",
            2000.0,
        ),
        // AWS publishes the framework allowance of a report plan as fixed.
        backup_plane(
            "L-9CAF0B92",
            "Frameworks per report plan",
            "frameworks per report plan",
            1000.0,
        )
        .fixed(),
        // The framework controls of the account, which the recorded listing publishes
        // under this code at its published default.
        backup_account_plane("L-B4021FB0", "Framework controls", 50.0),
        backup_account_plane("L-BD69F607", "Backup plans", 300.0),
        // The nest level of a backup: a DEPTH rather than a count of something, which is
        // why the recorded listing publishes its sentence neither in this service's
        // `Number of …` voice nor with the counted form's leading article.
        quota("Maximum backup nest level", 10.0)
            .code("L-C0A8C14B")
            .describe("Maximum number of nested levels allowed for backups"),
        backup_account_plane("L-C296F1F5", "Report plans", 20.0),
        backup_account_plane("L-E43E0ED6", "Frameworks", 10.0),
        // The metadata tags of one backup, which AWS publishes as fixed.
        backup_plane(
            "L-FB1D55EC",
            "Metadata tags per backup",
            "metadata tags per backup",
            50.0,
        )
        .fixed(),
        // The backup copies that may run at once against ONE supported service, which the
        // recorded listing publishes under this code at its published default and as NOT
        // adjustable.
        backup_plane(
            "L-FFD6444F",
            "Concurrent backup copies per supported service per account",
            "concurrent backup copies per supported service per account",
            5.0,
        )
        .fixed(),
    ]
}

/// EC2's account-wide resource quotas: the published EC2 quotas that are neither
/// vCPU quotas nor Dedicated Hosts quotas.
pub(super) fn ec2_resource_quotas() -> Vec<QuotaRow> {
    vec![
        quota("EC2-VPC Elastic IPs", 5.0).code("L-0263D0A3"),
        quota("AMI sharing", 500.0),
        quota("Launch templates per Region", 5000.0),
        quota("Versions per launch template", 10000.0),
        quota("Key pairs per Region", 5000.0),
        quota("Placement groups per Region", 500.0),
        quota("Partitions per partition placement group", 7.0).fixed(),
        quota("Active Spot Fleet requests per Region", 1000.0),
        quota("Target capacity per Spot Fleet request", 5000.0),
        quota("Active EC2 Fleets per Region", 1000.0),
        quota("Target capacity per EC2 Fleet", 5000.0),
        quota("Attributes per launch template", 300.0).fixed(),
    ]
}

/// Amazon EventBridge's published default-quota catalog, under the `ServiceCode` its
/// API endpoint uses.
///
/// SOURCE: AWS's published Service Quotas data for the `events` service code (the
/// "Amazon EventBridge quotas" page of the Amazon EventBridge User Guide, which is
/// what `aws service-quotas list-aws-default-service-quotas --service-code events`
/// reports). EventBridge publishes its resource planes beside a per-API REQUEST RATE
/// for each throttled API, which it names "<Api> throttle limit in transactions per
/// second": a rate quota, so each carries the one-second window AWS publishes it over
/// and the `AWS/Usage` `CallCount` metric of the API it throttles.
///
/// Which `QuotaCode` names which quota, and each code's adjustability, come from the
/// recorded default-quota listing of `events`: the code is the quota's identity, so a
/// row carries the name, value, unit, adjustability, window and metric of the quota
/// AWS publishes UNDER THAT CODE, never another quota's. Where that listing shows a
/// code names a quota whose name and value this catalog cannot cite, the row keeps the
/// facts the listing does state for it and no other row borrows the code.
///
/// A quota this catalog can name but whose AWS `QuotaCode` that listing does not state
/// is NOT published under another quota's code, and the stand-in code is not published
/// for this service either (the listing keys every row it carries on an AWS `L-` code,
/// so a stand-in row is a surplus entry): the replay plane, the `TestEventPattern` rate
/// and the `RemoveTargets` and `ListTargetsByRule` rates are therefore left to the
/// default-quota-set gap rather than served under the codes the listing binds to the
/// `DeleteEndpoint` and `PutEvents` rates, the event-bus plane, the API-destination
/// plane and the event-bus policy size. The code this catalog had served the event-bus
/// plane under a second time is left to that same gap: a quota it cannot cite is
/// published under no code at all.
///
/// That listing also states the quota published under four more codes this catalog had
/// bound to other planes: the CONTROL-PLANE request rate (`L-3C47459F`, a rate over the
/// one-second window, with the sentence it carries for the whole control plane rather
/// than for one API), the account's CONNECTIONS (`L-595D6D42`), the resource-policy SIZE
/// of a version 2 event bus (`L-5D1D13E3`, published in BYTES, with the sentence that
/// listing carries for it) and the sentence of the `PutEvents` rate (`L-9B653E91`), which
/// that listing words without the leading article the endpoint-API rates of this service
/// carry ([`events_api_rate_description`]). The `PutRule` rate those bindings displaced
/// names no code the listing states, so it is left to the default-quota-set gap.
///
/// The same listing states the two VERSION 2 planes `L-39263BDC` and `L-D082A4F6` publish:
/// the SUBSCRIBERS each version 2 event bus may carry — counted on the bus, metered by that
/// plane's own `AWS/Usage` resource count and adjustable for one bus — and the account's
/// version 2 EVENT SOURCES, which it publishes as adjustable, metered by that plane's
/// resource count and with the sentence it words the plane with. The per-event-bus RULE plane
/// and the ARCHIVE plane those two bindings displaced name no code the listing states, so
/// both are left to the default-quota-set gap rather than published under another quota's
/// code.
///
/// That listing also states the two VERSION 2 INGESTION rates `L-8331B29E` and `L-E2110C81`
/// publish — the events a custom version 2 event bus takes PER SECOND, and the combined
/// ingestion throughput and count of one Event Group per second — with the name and the
/// limit it carries for each, and the sentence it words each with. Both are published per
/// second, so each row carries the one-second window its own name states; that listing
/// states no usage series for either, so neither publishes one rather than the
/// `PutTargets` and `ListRules` call counts those codes had carried (see the module
/// header). Those two rates name no code the listing states, so they are left to the
/// default-quota-set gap.
pub(super) fn events_quotas() -> Vec<QuotaRow> {
    vec![
        // The RULE plane of an event bus as the account's own record reports it, under
        // the code the recorded listing binds it to and with the sentence that listing
        // carries for it — which is published without a closing period.
        quota("Number of rules", 300.0)
            .code("L-244521F2")
            .describe("Maximum number of rules an account can have per event bus"),
        // The target plane of a rule, which AWS publishes as fixed, under the code the
        // recorded listing binds it to, with the description that listing carries.
        quota("Targets per rule", 5.0)
            .code("L-388D1D08")
            .fixed()
            .describe("Maximum number of targets that can be associated with a rule"),
        // The SUBSCRIBERS of one version 2 event bus, under the code the recorded listing
        // binds that plane to: it publishes a resource count over the window those counts
        // are published on and a per-resource context, so it is a counted plane OF A
        // RESOURCE rather than a per-second rate, and an increase can be asked for one
        // bus. The version 2 planes of this service are counted on the version 2 event-bus
        // resource type and metered under that plane's own usage series, which is what
        // distinguishes them from the version 1 rule plane this code had carried — a plane
        // whose own code the listing does not state, so it is left to the
        // default-quota-set gap.
        quota("[EventsV2] Subscribers per V2 Event Bus", 10_000.0)
            .code("L-39263BDC")
            .adjustable_at(LEVEL_ALL, "AWS::EventsV2::EventBus")
            .counted_per_resource()
            .metric(usage_metric(
                "EventBridge",
                &[
                    ("Class", "None"),
                    ("Resource", "EventsV2/SubscribersPerEventBus"),
                    ("Type", "Resource"),
                ],
            ))
            .describe(
                "The maximum number of Subscribers that can be associated with each V2 \
                 Event Bus owned by this account, across all accounts it is shared with.",
            ),
        // The request rate of the service's whole CONTROL PLANE, under the code the
        // recorded listing binds it to: a rate over the one-second window, published at
        // the transactions per second and with the sentence that listing carries for it —
        // a sentence that names the control plane as a whole rather than one API, and
        // which the service words without the leading article its endpoint-API rates
        // carry. It publishes no usage metric, since it is not metered on one API's call
        // count. The ARCHIVE plane this catalog had served under the code is published
        // under `L-D082A4F6` below, the code the listing shows needs a row.
        quota(
            "Throttle limit in transactions per second for control plane APIs",
            50.0,
        )
        .code("L-3C47459F")
        .fixed()
        .period(1, "SECOND")
        .describe(
            "Maximum number of requests per second for EventBridge control plane API \
             operations. Additional requests are throttled.",
        ),
        // The DeleteEndpoint rate, one of the endpoint-API rates the service publishes
        // as fixed: the recorded listing binds this code to a rate — it carries the
        // one-second window of the class — and not to a counted plane.
        events_request_rate("L-5425B7E9", "DeleteEndpoint", 5.0).fixed(),
        // The INVOCATION rate of the account: published like a per-API rate — a
        // one-second window and an `AWS/Usage` `CallCount` metric — but metered under
        // the `Invocations` series rather than one API's, and described by what an
        // invocation IS rather than by the per-API sentence the rate class carries.
        events_request_rate("L-5540C5E3", "Invocations", 18_750.0).describe(
            "An invocation is an event matching a rule and being sent on to the rule's \
             targets. After the limit is reached, the invocations are throttled; that is, \
             they still happen but they are delayed.",
        ),
        // The CONNECTION plane of an account, under the code the recorded listing binds it
        // to, at the limit that listing carries for it and with the sentence it words the
        // plane with — the form this service words the API-destination and endpoint planes
        // of an account with, which the connections sit beside in its catalog. The `PutRule`
        // rate this catalog had served under the code names no code that listing states, so
        // it is left to the default-quota-set gap.
        quota("Connections", 3000.0)
            .code("L-595D6D42")
            .describe("The maximum number of connections per account per Region."),
        // The SIZE an event bus's version 2 resource policy may reach, under the code the
        // recorded listing binds it to, in the BYTES that listing publishes it in: a
        // measured quota rather than a count, so its unit is part of what the row
        // publishes. Its sentence is the one that listing carries for the row, which names
        // the policy the account manages itself and the policies written for a shared bus
        // that the quota does not count.
        quota("[EventsV2] Resource policy size per event bus", 20_480.0)
            .code("L-5D1D13E3")
            .unit("Bytes")
            .describe(
                "The maximum size, in bytes, of the customer-managed (default) resource \
                 policy of a V2 event bus. Policies that AWS Resource Access Manager \
                 writes for a shared bus do not count against this quota.",
            ),
        // The EVENT BUS plane of an account, which the recorded listing publishes under
        // this code with the sentence it carries for it.
        quota("Event buses", 100.0)
            .code("L-658A4FD9")
            .describe("Maximum event buses per account."),
        // The size of the pattern a rule matches events with, which AWS publishes in
        // CHARACTERS: a measured quota rather than a request rate, so it carries no
        // window and no call-count metric.
        quota("Event pattern size", 2048.0)
            .code("L-664C5505")
            .describe("Maximum size of an event pattern, in characters."),
        // The invocation rate of ONE API destination endpoint — the rate EventBridge
        // sends invocations to the endpoint at, not the rate of an API call — under the
        // code the recorded listing binds it to, with the value and the sentence that
        // listing carries for it.
        quota("Rate of invocations per API destination", 300.0)
            .code("L-755FD01C")
            .period(1, "SECOND")
            .describe(
                "The maximum number of invocations per second to send to each API \
                 destination endpoint per account per Region. Once the quota is met, \
                 future invocations to that API endpoint are throttled. The invocations \
                 will still occur, but are delayed.",
            ),
        // The events ONE custom version 2 event bus takes per second, under the code the
        // recorded listing binds that plane to and with the name and limit it carries for
        // it: a rate published PER SECOND, so the row carries the one-second window its own
        // name states. The `PutTargets` rate this code had carried is a different quota —
        // its sentence and its API call count belong to it, not here — and it names no code
        // the listing states, so it is left to the default-quota-set gap.
        quota("[EventsV2] Events per second per custom event bus", 500_000.0)
            .code("L-8331B29E")
            .fixed()
            .period(1, "SECOND")
            .describe(
                "The maximum number of events per second ingested per custom event bus, \
                 counted across all event sources and all accounts the bus is shared with.",
            ),
        // The PutEvents rate: the recorded listing binds this code to the rate of the
        // event-INGEST API, so the row carries that API's name, its transactions per
        // second, the one-second window of the class and the call count of that API. Its
        // published sentence is NOT the one the endpoint-API rates of this service carry
        // ([`events_api_rate_description`]): that listing words this one WITHOUT the
        // leading article, which is why it is stated here rather than built by the class.
        // The RemoveTargets rate this catalog had served under the code names no code the
        // listing states, so it is left to the default-quota-set gap rather than published
        // under another quota's code.
        quota("PutEvents throttle limit in transactions per second", 10_000.0)
            .code("L-9B653E91")
            .period(1, "SECOND")
            .metric(call_count_metric("EventBridge", "PutEvents"))
            .describe(
                "Maximum number of requests per second for PutEvents API. Additional \
                 requests are throttled.",
            ),
        events_request_rate("L-A8AFA624", "UpdateEndpoint", 5.0).fixed(),
        events_request_rate("L-CB72B930", "CreateEndpoint", 5.0).fixed(),
        // The account's version 2 EVENT SOURCES, under the code the recorded listing binds
        // that plane to: a count of resources in use, so it is metered by that plane's
        // `AWS/Usage` resource count over the window those counts are published on, and
        // that listing publishes it as adjustable. Its sentence is the one that listing
        // carries for the row, which counts the sources the ACCOUNT owns in a Region. The
        // ARCHIVE plane this code had carried names no code that listing states, so it is
        // left to the default-quota-set gap.
        quota("[EventsV2] Event Sources", 200.0)
            .code("L-D082A4F6")
            .metric(usage_metric(
                "EventBridge",
                &[
                    ("Class", "None"),
                    ("Resource", "EventsV2/EventSource"),
                    ("Type", "Resource"),
                ],
            ))
            .describe("The maximum number of Event Sources owned by this account per Region."),
        // NOT published here: the code this catalog had served the account's event-bus
        // plane under a second time. That plane is published under L-658A4FD9 above, the
        // code the listing binds it to, and the listing states no quota this catalog can
        // cite under this one, so it is left to the default-quota-set gap rather than
        // paired with a quota by guesswork.
        // An EventBridge v2 RESOURCE plane: a count of resources in use rather than a
        // request rate, so it is metered by that plane's `AWS/Usage` `ResourceCount`
        // over the window those counts are published on, not by an API call count.
        quota("[EventsV2] Event Buses", 5.0)
            .code("L-DF788473")
            .metric(usage_metric(
                "EventBridge",
                &[
                    ("Class", "None"),
                    ("Resource", "EventsV2/EventBus"),
                    ("Type", "Resource"),
                ],
            ))
            .describe(
                "The maximum number of V2 Event Buses owned by this account per Region. \
                 Does not include buses shared with this account.",
            ),
        // The combined ingestion throughput and count ONE version 2 Event Group takes per
        // second, under the code the recorded listing binds that plane to and with the name
        // and limit it carries for it — a rate, as the row above. The `ListRules` rate this
        // code had carried names no code that listing states, so it is left to the
        // default-quota-set gap.
        quota(
            "[EventsV2] Combined ingestion throughput and count per Event Group per second",
            1500.0,
        )
        .code("L-E2110C81")
        .fixed()
        .period(1, "SECOND")
        .describe(
            "The maximum event throughput per Event Group per Second. Counted as the sum of \
             (number of events) + (total size of those events in KB) delivered to a given \
             event group within any one-second window.",
        ),
        quota("Endpoints", 100.0)
            .code("L-EAC9A2AC")
            .describe("The maximum number of endpoints per account per Region."),
        // The API DESTINATION plane of an account, which the recorded listing publishes
        // under this code: a count of resources rather than a per-API rate, so it carries
        // neither a one-second window nor an API's call count, and it is published with
        // the spelling that listing carries for its name. The ListTargetsByRule rate this
        // catalog had served under the code names no code the listing states, so it is
        // left to the default-quota-set gap.
        quota("Api destinations", 3000.0)
            .code("L-FB1C3A6D")
            .describe("The maximum number of API destinations per account per Region."),
        // The SIZE of an event bus's resource policy, which AWS publishes in CHARACTERS
        // and points at the API a caller reads the current size with: a measured quota
        // rather than a request rate, so it carries no window and no call-count metric.
        quota("Event bus policy size", 10_240.0)
            .code("L-FC354966")
            .describe(
                "Maximum policy size, in characters. This policy size increases each time \
                 you grant access to another account. You can see your current policy and \
                 its size by using the DescribeEventBus API.",
            ),
    ]
}

/// One EventBridge per-API request-rate quota: the transactions per second EventBridge
/// serves calls of that one API at, metered by the API's own `AWS/Usage` `CallCount`
/// metric under the service's `AWS/Usage` display name, beside the sentence EventBridge
/// publishes for a request-rate quota ([`events_api_rate_description`]).
fn events_request_rate(code: &str, api_name: &str, transactions_per_second: f64) -> QuotaRow {
    quota(
        format!("{api_name} throttle limit in transactions per second"),
        transactions_per_second,
    )
    .code(code)
    .period(1, "SECOND")
    .metric(call_count_metric("EventBridge", api_name))
    .describe(&events_api_rate_description(api_name))
}

/// The `Description` EventBridge publishes for a per-API REQUEST-RATE quota, with the
/// API it throttles named in it.
///
/// SOURCE: the recorded default-quota listing of `events`, which carries this exact
/// sentence for the rate quota of its `CreateEndpoint` API. It is the wording of the
/// whole class — EventBridge words a throttled API's rate as a number of requests per
/// second for that API, not as a number of requests an account may make — so one
/// constructor fills it and two rows of the class cannot drift apart. It is NOT the
/// sentence other services word the same fact with ([`request_rate_description`]): pick
/// the one the service's own recorded rows carry.
fn events_api_rate_description(api_name: &str) -> String {
    format!(
        "The maximum number of requests per second for {api_name} API. Additional \
         requests are throttled."
    )
}

/// The `Description` AWS publishes for a per-API REQUEST-RATE quota, with the operation
/// it throttles named in it.
///
/// SOURCE: the recorded default-quota listing of `firehose`, which carries this exact
/// sentence for the rate quota of its `DeleteDeliveryStream` API. It is the wording of
/// the whole class, so one constructor fills it and two rows of the class cannot drift
/// apart.
///
/// The sentence is PER SERVICE: a service whose recorded rows word their rate differently
/// has its own constructor beside this one ([`api_rate_description`] for the service whose
/// rows read "The maximum number of <Api> API requests per second."), so a third copy is
/// never needed — pick the one the service's own recorded rows carry.
fn request_rate_description(api_name: &str) -> String {
    format!(
        "The maximum number of {api_name} requests you can make per second in this account \
         in the current Region."
    )
}

/// The `Description` Service Quotas publishes for a quota that throttles ONE API operation
/// to so many requests PER SECOND, for the service whose recorded rows word it this way.
///
/// The per-second wording is what distinguishes a RATE quota from a count of the same name,
/// and it is fixed text around the operation's own name — the recorded applied-quota
/// listing of `lambda` carries exactly this sentence for its `Rate of <Api> API requests`
/// rows — so every row of the class is described through this one function rather than by a
/// sentence written out per row. It sits beside [`request_rate_description`] because the
/// two are the SAME fact worded as two services publish it.
fn api_rate_description(api_name: &str) -> String {
    format!("The maximum number of {api_name} API requests per second.")
}

/// The `Description` Service Quotas publishes for the BURST allowance beside such a rate:
/// how many of that operation's requests may arrive AT ONCE rather than the steady rate
/// they may keep up.
///
/// SOURCE: the recorded applied-quota listing of `lambda`, which carries this exact
/// sentence for the burst allowance of its `ResumeMicrovm` API. Like
/// [`api_rate_description`] it is fixed text around the operation's own name, so every row
/// of the class is described through this one function rather than by a sentence written
/// out per row.
fn api_burst_rate_description(api_name: &str) -> String {
    format!("The maximum number of {api_name} API requests that can be sent in one burst.")
}

/// The `Description` a service publishes for a per-API REQUEST-RATE quota it words as the
/// REQUESTS PER SECOND it serves and the INTERVAL it rejects the rest of, with the service
/// that rejects them and the operation it throttles named in it.
///
/// SOURCE: the recorded default-quota listings of `kms` and `scheduler`, which carry this
/// exact sentence for the rate quotas of those services with their own names in it. It is
/// the same fact [`request_rate_description`] and [`api_rate_description`] word the other
/// two ways, so a service's rows carry whichever sentence that service's recorded rows do,
/// and the one every service of this wording shares is built here rather than written out
/// per service.
///
/// `service_display_name` is the name the service rejects requests under, which is also its
/// `AWS/Usage` display name.
fn interval_rate_description(service_display_name: &str, api_name: &str) -> String {
    format!(
        "Maximum {api_name} requests per second. When you reach this quota, \
         {service_display_name} rejects requests for this operation for the remainder of \
         the interval."
    )
}

/// One quota published as a COUNT of the resources of one plane in use: the plane's
/// `AWS/Usage` `ResourceCount` meters it ([`usage_metric`]), so the row also carries the
/// window those counts are published over, and its `Description` is the sentence AWS
/// publishes for a counted plane with what the plane counts named in it.
///
/// `usage_service_name` is the service's `AWS/Usage` display name, never its
/// `ServiceCode` (see [`aws_usage_metric`]); `resource` is the series CloudWatch
/// publishes the count under and `counted` what the quota counts, as the quota's own
/// published text names it. One constructor fills the class so two metered planes
/// cannot drift apart, the way [`request_rate`] does for the rate class.
fn resource_count_plane(
    code: &str,
    quota_name: &str,
    value: f64,
    usage_service_name: &str,
    resource: &str,
    counted: &str,
) -> QuotaRow {
    quota(quota_name, value)
        .code(code)
        .metric(usage_metric(
            usage_service_name,
            &[
                ("Class", "None"),
                ("Resource", resource),
                ("Type", "Resource"),
            ],
        ))
        .describe(&format!(
            "The maximum number of {counted} in this account in the current Region."
        ))
}

/// One per-API REQUEST-RATE quota of a service that publishes its API throttles under
/// the name `Rate of <Api> requests`: a rate, so it carries the one-second window AWS
/// publishes such a quota over and the `AWS/Usage` `CallCount` metric of the API it
/// throttles ([`call_count_metric`]), beside the sentence AWS publishes for the class
/// with the operation named in it.
///
/// `usage_service_name` is the service's `AWS/Usage` display name, never its
/// `ServiceCode` (see [`aws_usage_metric`]).
fn request_rate(
    code: &str,
    usage_service_name: &str,
    api_name: &str,
    requests_per_second: f64,
) -> QuotaRow {
    quota(
        format!("Rate of {api_name} requests"),
        requests_per_second,
    )
    .code(code)
    .period(1, "SECOND")
    .metric(call_count_metric(usage_service_name, api_name))
    .describe(&request_rate_description(api_name))
}

/// Amazon Data Firehose's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `firehose` service code (the
/// "Amazon Data Firehose quotas" page of its developer guide): the delivery-stream
/// planes beside the control-plane API rates that page publishes as so many
/// transactions per second. Which `QuotaCode` names which API's rate, that the service
/// publishes its control-plane rates as NOT adjustable, the `AWS/Usage` display name
/// the usage of each is published under, and the API each row's metric is published
/// against come from the recorded default-quota listing of `firehose`.
///
/// That listing binds three codes to the DATA-PLANE rates of a delivery stream (the
/// records, the Put requests and the data it takes per second) rather than to the
/// `ListDeliveryStreams`, `PutRecord` and `PutRecordBatch` call rates this catalog had
/// published under them; those three call rates name no code the listing states, so
/// they are left to the default-quota-set gap rather than served under a data-plane
/// quota's code.
pub(super) fn firehose_quotas() -> Vec<QuotaRow> {
    // Firehose publishes its control-plane API rates as NOT adjustable.
    let rate = |code: &str, api: &str, per_second: f64| {
        request_rate(code, FIREHOSE_USAGE_SERVICE, api, per_second).fixed()
    };
    vec![
        rate("L-040D05FF", "CreateDeliveryStream", 5.0),
        rate("L-09E8B729", "StopDeliveryStreamEncryption", 5.0),
        rate("L-0D32C2BC", "StartDeliveryStreamEncryption", 5.0),
        // The delivery-stream plane of the account: a count of RESOURCES, so it is
        // metered by that plane's `AWS/Usage` resource count rather than by the call
        // count of an API, and carries no one-second rate window. The resource count of
        // this plane is published under the service's SHORT `AWS/Usage` display name,
        // which is the `Service` dimension the recorded row carries — not the longer
        // one its API call counts are published under.
        quota("Delivery streams", 5000.0)
            .code("L-14BB0BE7")
            .metric(usage_metric(
                "Firehose",
                &[
                    ("Class", "None"),
                    ("Resource", "DeliveryStreams"),
                    ("Type", "Resource"),
                ],
            ))
            .describe(
                "The maximum number of delivery streams you can create in this account in the \
                 current Region.",
            ),
        // The data-plane RATES of one delivery stream — the records, the Put requests and
        // the data a stream takes per second — which the recorded listing binds to these
        // three codes. Each is a rate, so it carries the one-second window the service
        // publishes it over, and none of them is an API call count. Each carries the
        // sentence the recorded listing states for it, which describes the capacity of ONE
        // delivery stream in the current Region rather than an account-wide allowance.
        quota("Rate of records", 500_000.0)
            .code("L-17D4EADE")
            .fixed()
            .period(1, "SECOND")
            .describe(
                "The maximum capacity in records per second for a delivery stream in the \
                 current Region.",
            ),
        // The DYNAMIC PARTITION plane of one delivery stream, which the service
        // publishes as fixed: a count of the partitions a stream may have rather than a
        // request rate, so it carries neither a window nor an API's call count.
        quota("Dynamic Partitions", 500.0)
            .code("L-23F03908")
            .fixed()
            .describe(
                "The maximum number of dynamic partitions for a delivery stream in the \
                 current Region.",
            ),
        rate("L-36A7E04C", "ListTagsForDeliveryStream", 5.0),
        rate("L-3A800C3A", "DeleteDeliveryStream", 5.0),
        rate("L-47C73A38", "UntagDeliveryStream", 5.0),
        rate("L-61E2CA1D", "DescribeDeliveryStream", 5.0),
        quota("Rate of Put requests", 2000.0)
            .code("L-7681C790")
            .fixed()
            .period(1, "SECOND")
            .describe(
                "The maximum number of combined PutRecord and PutRecordBatch requests per \
                 second for a delivery stream in the current Region.",
            ),
        quota("Rate of data", 5.0)
            .code("L-937C879B")
            .fixed()
            .period(1, "SECOND")
            .describe(
                "The maximum capacity in mebibyte per second for a delivery stream in the \
                 current Region.",
            ),
        rate("L-CC1FDDAA", "UpdateDestination", 5.0),
        rate("L-ED7DA7FC", "TagDeliveryStream", 5.0),
        // A control-plane rate the service meters in its OWN metric namespace rather
        // than with an `AWS/Usage` call count, which is the metric the recorded row for
        // this code carries.
        quota("Rate of ListDeliveryStream requests", 5.0)
            .code("L-FDED3C5B")
            .period(1, "SECOND")
            .metric(firehose_request_metric("ListDeliveryStreams.Requests"))
            .fixed()
            .describe(&request_rate_description("ListDeliveryStream")),
    ]
}

/// The `UsageMetric` of an Amazon Data Firehose quota the service meters in its OWN
/// metric namespace rather than in `AWS/Usage`.
///
/// Such a metric needs no dimension to identify the series it measures, so it carries
/// the EMPTY dimension map the model's `@length 0..10` allows, and its statistic is
/// `Sum` because a rate is the requests ADDED UP over the quota's window.
fn firehose_request_metric(metric_name: &str) -> MetricInfo {
    MetricInfo {
        metric_namespace: Some("AWS/Firehose".to_string()),
        metric_name: Some(metric_name.to_string()),
        metric_dimensions: Some(std::collections::HashMap::new()),
        metric_statistic_recommendation: Some("Sum".to_string()),
    }
}

/// The name `AWS/Usage` publishes Amazon Data Firehose's API call counts under.
///
/// SOURCE: the `Service` dimension of the `AWS/Usage` `CallCount` metrics the recorded
/// default-quota listing of `firehose` carries. It is the value a `GetMetricData` query
/// has to name, so it is held once here rather than spelled at each row.
const FIREHOSE_USAGE_SERVICE: &str = "Kinesis Firehose";

/// AWS Firewall Manager's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `fms` service code (the "AWS
/// Firewall Manager quotas" page of its developer guide): the organization-wide
/// policy, list and resource-set planes, beside the per-API request rates the service
/// publishes for its control plane. Which `QuotaCode` names which quota and each code's
/// adjustability come from the recorded default-quota listing of `fms`, which binds the
/// code this catalog had published the `BatchAssociateResource` rate under to the Amazon
/// VPC instances a common security group policy may have in scope, and the code it had
/// published the `ListPolicies` rate under to the organizational units one policy may
/// have in scope; those two call rates name no code the listing states, so they are left
/// to the default-quota-set gap.
///
/// That listing states the quota published under four more codes this catalog had bound to
/// per-API rates, and each is published below under the code it names: the AWS WAF Classic
/// rule groups ONE such policy may use (`L-743D9B7E`, with the sentence that listing
/// carries for it), the stateful rule group CAPACITY one Network Firewall policy may use
/// (`L-5AB0AC42`), and the two custom-managed PROTOCOL-LIST planes — the lists an account
/// may define (`L-C6CF2DBB`) and the lists any one setting of a content-audit security
/// group policy may use (`L-4E3D82C8`). Those two mirror the custom-managed
/// APPLICATION-LIST planes already published under `L-0E131699` and `L-49265FF2`, whose
/// names and sentences differ only in the word `application`, so the protocol rows carry
/// that class's limit and wording with the one word changed.
///
/// The `GetNotificationChannel`, `GetAdminAccount`, `DeleteResourceSet` and
/// `ListMemberAccounts` rates those four bindings displaced name no code the listing
/// states, so they are left to the default-quota-set gap.
///
/// That listing states three further policy-CAPACITY quotas and the sentence of a fourth,
/// each published below under the code it names: the inbound/outbound rules one Network ACL
/// policy may use (`L-7AB3A351`), the PRIMARY security groups one common security group
/// policy may use (`L-72AC804F`), the VPCs a single Network Firewall policy may remediate
/// automatically (`L-BCA8AD34`, which that listing publishes as not adjustable and with the
/// sentence it words that plane with), and the sentence of the stateful rule group
/// capacity (`L-5AB0AC42`), which this service publishes with two spaces in it. The
/// `GetProtectionStatus`, `GetAppsList` and `ListComplianceStatus` rates those three
/// bindings displaced name no code the listing states, so they too are left to the
/// default-quota-set gap: a capacity limit and a throttle rate are different quotas, and a
/// client that resolves a policy's capacity by its code must not be handed a per-second
/// rate.
///
/// The listing also states three further policy and admin-account CAPACITY quotas, each
/// published below under the code it names: the ACCOUNTS one Firewall Manager admin account
/// may manage (`L-450C679C`), the accounts one policy may EXPLICITLY include or exclude in a
/// Region (`L-98694ACE`) and the RULE GROUPS one AWS WAF policy may use (`L-CA0A307F`). It
/// states no sentence for the first two, so each publishes none rather than one worded here;
/// the third's is the per-policy class sentence above with its own plane and policy type in
/// it. The `DeletePolicy`, `GetViolationDetails` and `ListProtocolsLists` rates those three
/// bindings displaced name no code the listing states, so they are left to the
/// default-quota-set gap.
///
/// The listing states the quota published under three further codes, two of which this
/// catalog had bound to per-API rates, and each is published below under the code it names:
/// the TAGS one policy may use to include or exclude its resources (`L-07FCB28B`, with the
/// limit and the sentence it states for the row), the IPV4 CIDRS one Network Firewall policy
/// may use (`L-F4032167`, at the limit it states) and the STATEFUL RULE GROUPS of such a
/// policy (`L-9E030C62`, whose limit and adjustability it reports no divergence in, so both
/// stay as that code has carried them). The last two carry this service's per-policy count
/// sentence with their own plane and policy type named in it. The organization-wide
/// application-list plane `L-07FCB28B` had carried and the `PutPolicy` and `ListAppsLists`
/// rates the other two displaced name no code that listing states, so they are left to the
/// default-quota-set gap.
///
/// The listing also shows that the other codes this catalog publishes rates and
/// organization-wide list planes under carry quotas other than the ones served here —
/// `L-DE1D154D` a Network Firewall policy limit among them — but states neither their names
/// nor their limits or sentences, so each keeps the row it has carried rather than being
/// paired with a quota by guesswork, which the module header is the standing rule for.
pub(super) fn fms_quotas() -> Vec<QuotaRow> {
    let rate =
        |code: &str, api: &str, per_second: f64| request_rate(code, "Firewall Manager", api, per_second);
    vec![
        quota("Applications per application list", 50.0)
            .code("L-0745D646")
            .describe(
                "The maximum number of applications that you can define in an application \
                 list.",
            ),
        // The TAGS one policy may use to include or exclude the resources it applies to,
        // under the code the recorded listing binds that plane to, at the limit and with
        // the sentence it states for it: a count of what one policy may carry rather than
        // the organization-wide application-list plane this catalog had served under the
        // code. That plane names no code the listing states, so it is left to the
        // default-quota-set gap rather than published under another quota's code.
        quota("Tags to include or exclude resources per policy", 8.0)
            .code("L-07FCB28B")
            .describe(
                "The maximum number of tags that you can use to include or exclude \
                 resources for a Firewall Manager policy.",
            ),
        quota("Protocols lists per organization", 20.0)
            .code("L-0B28E140")
            .describe("The maximum number of protocols lists per organization."),
        // The custom-managed application lists an ACCOUNT may define, under the code the
        // recorded listing binds that plane to, with the value and the sentence that
        // listing carries for it.
        quota("Custom managed application lists per account", 10.0)
            .code("L-0E131699")
            .describe(
                "The maximum number of custom managed application lists that you can \
                 define for an account.",
            ),
        quota("Partner rule groups per AWS WAF policy", 1.0)
            .code("L-1608788B")
            .describe(
                "The maximum number of partner rule groups that can be applied to a single \
                 policy, limited by Web Application Firewall WebACL limits.",
            ),
        rate("L-1E778CA5", "AssociateThirdPartyFirewall", 5.0).fixed(),
        // The Amazon VPC instances one COMMON SECURITY GROUP policy may have in scope,
        // which the recorded listing publishes under this code: a counted plane rather
        // than a request rate, so it carries neither a window nor an API's call count.
        quota(
            "Amazon VPC instances in scope of a common security group policy",
            100.0,
        )
        .code("L-25F99602")
        .describe(
            "The maximum number of Amazon VPC instances that you can have in scope per \
             Firewall Manager common security group policy per account. This number \
             represents the combined count of VPCs that you own and VPCs that are shared \
             with you.",
        ),
        // The security groups ONE content-audit policy may audit, under the code the
        // recorded listing binds that plane to: a count rather than a request rate.
        quota(
            "Audit security groups per security group content audit policy",
            1.0,
        )
        .code("L-3BC4947E")
        .describe(
            "The maximum number of audit security groups that you can use in a Firewall \
             Manager content audit security group policy.",
        ),
        rate("L-3DCEAE01", "DeleteAppsList", 5.0),
        // A COUNT of the resources in one resource set, which the recorded listing
        // publishes under this code: a plane rather than a request rate, so it carries
        // neither a window nor an API's call count.
        quota("Resources per resource set", 100.0)
            .code("L-3F3557EB")
            .describe(
                "The maximum number of resources that a single resource set can contain.",
            ),
        // The ACCOUNTS one Firewall Manager admin account may manage, under the code the
        // recorded listing binds that plane to and at the limit it carries for it: a count
        // of what an admin account reaches rather than a request rate, so it carries neither
        // a window nor an API's call count. That listing states no sentence for the row, so
        // it publishes none rather than the `DeletePolicy` rate's (see the module header);
        // that rate names no code the listing states, so it is left to the
        // default-quota-set gap.
        quota("Accounts per Firewall Manager admin", 10_000.0).code("L-450C679C"),
        // The custom-managed-list plane of a content-audit security group policy, which
        // the recorded listing publishes under this code: a plane, as above.
        quota(
            "Custom managed application lists in any content audit security group policy setting",
            1.0,
        )
        .code("L-49265FF2")
        .describe(
            "The maximum number of custom managed application lists that you can use in \
             any setting in a Firewall Manager content audit security group policy.",
        ),
        // The custom-managed PROTOCOL-LIST plane of a content-audit security group policy,
        // under the code the recorded listing binds it to: a count of the lists one setting
        // may use rather than a request rate, so it carries neither a window nor an API's
        // call count. Its limit and sentence are the application-list plane's above with
        // the one word changed, which is how this service publishes the pair. The
        // `DeleteResourceSet` rate this catalog had served under the code names no code the
        // listing states, so it is left to the default-quota-set gap.
        quota(
            "Custom managed protocol lists in any content audit security group policy setting",
            1.0,
        )
        .code("L-4E3D82C8")
        .describe(
            "The maximum number of custom managed protocol lists that you can use in any \
             setting in a Firewall Manager content audit security group policy.",
        ),
        quota("Resource sets per Firewall Manager admin account", 20.0)
            .code("L-573ADF04")
            .describe(
                "The maximum number of resource sets that you can create under a single \
                 Firewall Manager admin account.",
            ),
        // The stateful rule group CAPACITY one Network Firewall policy may use, under the
        // code the recorded listing binds it to, at the capacity it states for it: a
        // capacity plane rather than a request rate, so it carries neither a window nor an
        // API's call count. Its sentence is the one that listing carries for the row, which
        // this service publishes with two spaces between `stateful` and `rule`. The
        // `GetAdminAccount` rate this catalog had served under the code names no code the
        // listing states, so it is left to the default-quota-set gap.
        quota("Stateful rule group capacity per Network Firewall policy", 30_000.0)
            .code("L-5AB0AC42")
            .describe(
                "The maximum number of rules that can be included in a stateful  rule \
                 group within a Firewall Manager Network Firewall policy.",
            ),
        // The PRIMARY security groups one common security group policy may use, under the
        // code the recorded listing binds that plane to and at the limit it states for it:
        // a count of what one policy may use rather than a request rate, so it carries
        // neither a window nor an API's call count. Its sentence is the one this service
        // publishes EVERY per-policy count with — `The maximum number of <plane> that you
        // can use in a Firewall Manager <policy type> policy.`, the form the recorded rows
        // of the network ACL rules below and of the AWS WAF Classic rule groups, the audit
        // security groups and both custom-managed-list planes above carry verbatim — with
        // this plane and this policy type named in it.
        quota("Primary security groups per common security group policy", 3.0)
            .code("L-72AC804F")
            .describe(
                "The maximum number of primary security groups that you can use in a \
                 Firewall Manager common security group policy.",
            ),
        quota("Protocols per protocol list", 5.0)
            .code("L-742188BD")
            .describe("The maximum number of protocols that you can define in a protocol list."),
        // The AWS WAF Classic rule groups ONE AWS WAF Classic policy may use, under the
        // code the recorded listing binds it to, at the limit and with the sentence it
        // states for it, and as NOT adjustable — a count of what a policy may hold rather
        // than a request rate. The `GetNotificationChannel` rate this catalog had served
        // under the code names no code the listing states, so it is left to the
        // default-quota-set gap.
        quota("AWS WAF Classic rule groups per AWS WAF Classic policy", 2.0)
            .code("L-743D9B7E")
            .fixed()
            .describe(
                "The maximum number of AWS WAF Classic rule groups that you can use in a \
                 Firewall Manager AWS WAF Classic policy.",
            ),
        rate("L-74591874", "GetPolicy", 20.0).fixed(),
        // The inbound/outbound RULES one Network ACL policy may use, under the code the
        // recorded listing binds that plane to, at the limit and with the sentence it
        // states for it: a count of what one policy may use rather than a request rate.
        quota("Inbound/outbound rules per network ACL policy", 5.0)
            .code("L-7AB3A351")
            .describe(
                "The maximum number of inbound/outbound rules that you can use in a \
                 Firewall Manager Network ACL policy.",
            ),
        rate("L-7F63BF51", "GetProtocolsList", 20.0).fixed(),
        rate("L-941CF907", "GetResourceSet", 20.0).fixed(),
        // The accounts a policy may EXPLICITLY include or exclude in a Region, under the
        // code the recorded listing binds that plane to and at the limit it carries for it:
        // a count of a policy's scope rather than a request rate. That listing states no
        // sentence for the row, so it publishes none rather than the `GetViolationDetails`
        // rate's, which names no code the listing states and is therefore left to the
        // default-quota-set gap.
        quota(
            "Explicitly included or excluded accounts per policy per Region",
            200.0,
        )
        .code("L-98694ACE"),
        // The STATEFUL RULE GROUPS one Network Firewall policy may use, under the code the
        // recorded listing binds that plane to: a count of what one policy may use rather
        // than the `ListAppsLists` rate this catalog had served under the code, so it
        // carries neither a window nor an API's call count. That listing reports no
        // divergence in the row's limit or adjustability, so both stay as this code has
        // carried them, and its sentence is the one this service publishes EVERY per-policy
        // count with (see `L-72AC804F` above) with this plane and this policy type named in
        // it. The displaced rate names no code the listing states, so it is left to the
        // default-quota-set gap.
        quota("Stateful rule groups per Network Firewall policy", 20.0)
            .code("L-9E030C62")
            .fixed()
            .describe(
                "The maximum number of stateful rule groups that you can use in a Firewall \
                 Manager Network Firewall policy.",
            ),
        // The VPCs ONE Network Firewall policy may remediate automatically, under the code
        // the recorded listing binds that plane to, at the limit, with the adjustability and
        // with the sentence it states for it: a count of what one policy reaches rather than
        // a request rate, so it carries neither a window nor an API's call count.
        quota(
            "VPCs that a single Network Firewall policy can automatically remediate",
            1000.0,
        )
        .code("L-BCA8AD34")
        .fixed()
        .describe(
            "The maximum number of VPCs that a single Firewall Manager Network Firewall \
             policy can automatically remediate.",
        ),
        // The custom-managed PROTOCOL LISTS an ACCOUNT may define, under the code the
        // recorded listing binds that plane to: the account-wide half of the pair whose
        // per-policy half is published under `L-4E3D82C8` above, carrying the
        // application-list plane's limit and sentence with the one word changed. The
        // `ListMemberAccounts` rate this catalog had served under the code names no code
        // the listing states, so it is left to the default-quota-set gap.
        quota("Custom managed protocol lists per account", 10.0)
            .code("L-C6CF2DBB")
            .describe(
                "The maximum number of custom managed protocol lists that you can define \
                 for an account.",
            ),
        // The ORGANIZATIONAL UNITS one policy may have in scope, which the recorded
        // listing publishes under this code: a counted plane of a policy's scope rather
        // than a request rate, so it carries neither a window nor an API's call count. The
        // `ListPolicies` rate this catalog had served under the code names no code the
        // listing states, so it is left to the default-quota-set gap.
        quota("Organizational units in scope per policy per Region", 20.0)
            .code("L-C80E7B9E")
            .describe(
                "The maximum number of organizational units that can be in scope of a \
                 Firewall Manager policy for any Region.",
            ),
        // The RULE GROUPS one AWS WAF policy may use, under the code the recorded listing
        // binds that plane to and at the limit it carries for it: a count of what one policy
        // may use rather than a request rate, so it carries neither a window nor an API's
        // call count. Its sentence is the one this service publishes EVERY per-policy count
        // with (see `L-72AC804F` above), with this plane and this policy type named in it.
        // The `ListProtocolsLists` rate this code had carried names no code the listing
        // states, so it is left to the default-quota-set gap.
        quota("Rule groups per AWS WAF policy", 50.0)
            .code("L-CA0A307F")
            .describe(
                "The maximum number of rule groups that you can use in a Firewall Manager \
                 AWS WAF policy.",
            ),
        // A code the recorded listing shows publishes a Network Firewall policy limit
        // rather than the `PutNotificationChannel` rate this row carries, while naming
        // neither that limit's plane nor its figure. So the row keeps what it has carried
        // until that quota can be sourced, the way the module header states, rather than
        // being paired with a plane by guesswork.
        rate("L-DE1D154D", "PutNotificationChannel", 5.0),
        // The IPV4 CIDRS one Network Firewall policy may use, under the code the recorded
        // listing binds that plane to and at the limit it states for it: a count of what one
        // policy may use rather than the `PutPolicy` rate this catalog had served under the
        // code, so it carries neither a window nor an API's call count. Its sentence is this
        // service's per-policy count sentence with this plane and this policy type named in
        // it. The displaced rate names no code the listing states, so it is left to the
        // default-quota-set gap.
        quota("IPV4 CIDRs for a Network Firewall policy", 50.0)
            .code("L-F4032167")
            .describe(
                "The maximum number of IPV4 CIDRs that you can use in a Firewall Manager \
                 Network Firewall policy.",
            ),
    ]
}

/// Amazon FSx's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `fsx` service code (the "Quotas"
/// page of the Amazon FSx user guides). FSx publishes its resource planes PER FILE
/// SYSTEM TYPE — the file systems, the storage capacity, the IOPS and the throughput
/// capacity of each of the four file-system types it serves — which is why the rows are
/// named for the type rather than for FSx as a whole. A throughput row carries the unit
/// AWS publishes it in rather than being a count. Which `QuotaCode` names which type's
/// plane, each code's adjustability and the unit each row is published in come from the
/// recorded default-quota listing of `fsx`, which is also where the wording of the rows
/// whose published description it states comes from. That listing binds the Windows
/// throughput plane, the NetApp ONTAP file-system plane, the Lustre Persistent
/// Intelligent-Tiering read cache and the Lustre persistent_1 file-system plane to codes
/// other than the ones this catalog had published them under, so each row below is
/// published under the code the listing binds ITS quota to; the codes they vacate, and
/// the ONTAP per-file-system volume plane whose own code the listing does not state, name
/// no quota this catalog can cite, so nothing is published under them.
///
/// That listing also states that this service words a count plane as the resources "that
/// you can create in this account" rather than ones it may "have", which is the sentence
/// the scratch-Lustre and NetApp ONTAP file-system rows carry; that the Windows family's
/// total SSD IOPS is published under `L-901C77F5` and the LUSTRE backups under
/// `L-CD5E0524`, each with the sentence it carries for that row; and that it carries rows
/// for `L-8F1B9C74` (the storage capacity of the Lustre Persistent_2 deployment, at the
/// capacity and adjustability it states for it, with the sentence it words that plane
/// with), `L-4EDE4065` and `L-7D5FDD38`. The ONTAP storage-virtual-machine and OpenZFS
/// per-volume backup planes those two sourced bindings displaced are published under the
/// last two codes, whose own quotas nothing available here names (see the module header).
///
/// The same listing states the quota published under two further codes this catalog had
/// bound to per-file-system planes, and each is published below under the code it names:
/// the Amazon File Cache CACHES of the Lustre Cache_1 type (`L-60836D3E`) and the STORAGE
/// CAPACITY of the Lustre scratch deployment (`L-AD2FC696`). This service publishes a
/// per-deployment capacity plane as the capacity an account may configure "for all Amazon
/// FSx for Lustre <deployment> file systems in this account", which is the sentence the
/// scratch and Persistent_2 rows carry. The Lustre data-repository-association and ONTAP
/// per-volume backup planes those two bindings displaced name no code that listing states,
/// so they are left to the default-quota-set gap rather than published under another
/// quota's code.
///
/// The listing also states the quota published under four further codes this catalog had
/// bound to other per-file-system planes, and each is published below under the code it
/// names: the user-initiated BACKUPS of the OpenZFS family (`L-DD0F7417`), the HDD storage
/// capacity of the WINDOWS family (`L-84EAF187`), and the THROUGHPUT capacity
/// (`L-C5F860DD`) and the SSD IOPS (`L-57578687`) of the NetApp ONTAP family. It states no
/// sentence for any of the four, so each publishes none rather than the sentence of the
/// plane its code had carried (see the module header); those planes name no code it states,
/// so they are left to the default-quota-set gap.
///
/// The listing also states the quota published under three further codes this catalog had
/// bound to other per-family planes, and each is published below under the code it names:
/// the FILE SYSTEMS of the Windows File Server family (`L-5B89F9CE`), the THROUGHPUT
/// capacity of the OpenZFS family (`L-4EDE4065`) and the SSD STORAGE CAPACITY of that same
/// family (`L-88479C21`, whose own capacity it does not state, so the row carries the figure
/// this service publishes for that class as the Windows row carries it). Each is worded as
/// this service words its own class of plane \u2014 a count of the file systems an account may
/// create, a family's total throughput in MBps, a family's SSD capacity in GiB. The Lustre
/// total-capacity plane the first binding displaced is published under `L-0CD18A5D`, a code
/// the listing shows needs a row; the ONTAP per-file-system storage-virtual-machine and
/// total-SSD-IOPS planes the other two displaced name no code it states, so they are left to
/// the default-quota-set gap.
///
/// The listing shows the remaining codes of this table carry quotas other than the ones
/// served here but states neither their names nor their limits or sentences, so each
/// keeps the row it has carried.
pub(super) fn fsx_quotas() -> Vec<QuotaRow> {
    let rate = |code: &str, api: &str, per_second: f64| request_rate(code, "FSx", api, per_second);
    vec![
        // A code the recorded listing carries a row for and whose own published quota
        // nothing available here names, so it carries the plane the sourced `L-5B89F9CE`
        // binding displaced: the total storage capacity of the Lustre family, at the
        // capacity and with the sentence it was published under. It is not a claim that AWS
        // publishes that plane under this code — see the module header — and it is replaced
        // the moment the quota this code publishes can be sourced.
        quota("Lustre total storage capacity", 1_048_576.0)
            .code("L-0CD18A5D")
            .describe("The maximum total storage capacity of Lustre file systems."),
        quota("Lustre Cache_1 storage capacity", 100_800.0)
            .code("L-15D9FE87")
            .describe(
                "The maximum amount of storage capacity (in GiB) that you can configure in \
                 this account for all Amazon File Cache caches with cache type Lustre and \
                 deployment type Cache_1.",
            ),
        quota("OpenZFS provisioned SSD read cache storage capacity", 262_144.0)
            .code("L-4E6C2FB3")
            .describe(
                "The maximum amount of provisioned SSD read cache storage capacity (in GiB) \
                 that you can configure for all Amazon FSx for OpenZFS file systems in this \
                 account.",
            ),
        // The THROUGHPUT capacity of the OpenZFS family, under the code the recorded listing
        // binds that plane to and at the capacity it states for it: a plain measured quota,
        // so its `Unit` is the catalog's `None` rather than a throughput unit, and its
        // sentence is the one this service words a per-family throughput plane with (see
        // `L-FD89CA8A`). The ONTAP per-file-system storage-virtual-machine plane this code
        // had carried names no code the listing states, so it is left to the
        // default-quota-set gap.
        quota("OpenZFS throughput capacity", 10_240.0)
            .code("L-4EDE4065")
            .describe(
                "The total amount of throughput capacity (in MBps) allowed for all Amazon \
                 FSx for OpenZFS file systems in this account.",
            ),
        // NOT published here: the three codes this catalog had served the Windows
        // throughput plane, the NetApp ONTAP file-system plane and the ONTAP throughput
        // plane under. The listing binds the first two planes, and the Lustre Persistent
        // Intelligent-Tiering read cache, to the codes they are published under below,
        // and states no quota this catalog can cite under the codes they vacate, so those
        // are left to the default-quota-set gap rather than paired by guesswork.
        // The SSD IOPS of the NetApp ONTAP family, under the code the recorded listing
        // binds that plane to and at the IOPS it carries for it. That listing states no
        // sentence for the row, so it publishes none rather than the Windows per-file-system
        // backup plane's, which this code had carried; that plane names no code the listing
        // states, so it is left to the default-quota-set gap.
        quota("ONTAP SSD IOPS", 2_000_000.0).code("L-57578687"),
        quota("Lustre file systems", 100.0)
            .code("L-59D0763F")
            .describe("The maximum number of Lustre file systems."),
        // The FILE-SYSTEM plane of the Windows File Server family, under the code the
        // recorded listing binds it to, with the name and the limit it states for the row:
        // a count of what an account may create, so it carries this service's per-family
        // file-system sentence (see `L-C28C1403` and `L-C48231E5`) with this family named in
        // it. The Lustre total-capacity plane this code had carried is published under
        // `L-0CD18A5D` above, a code that listing shows needs a row.
        quota("Windows file systems", 100.0)
            .code("L-5B89F9CE")
            .describe(
                "The maximum number of Amazon FSx for Windows File Server file systems that \
                 you can create in this account.",
            ),
        // The Amazon File Cache CACHES of the Lustre Cache_1 type, under the code the
        // recorded listing binds that plane to, at the limit and with the sentence it
        // states for it: a count of the caches an account may create, beside the capacity
        // plane of the same type published under `L-15D9FE87` above. The per-file-system
        // data-repository-association plane this catalog had served under the code names no
        // code the listing states, so it is left to the default-quota-set gap.
        quota("Lustre Cache_1 caches", 100.0)
            .code("L-60836D3E")
            .describe(
                "The maximum number of Amazon File Cache caches with cache type Lustre and \
                 deployment type Cache_1 that you can create in this account.",
            ),
        quota("Lustre backups per file system", 500.0)
            .code("L-736F3D6F")
            .describe("The maximum number of backups per Lustre file system."),
        // A code the recorded listing carries a row for and whose own published quota
        // nothing available here names, so it carries the plane the sourced `L-CD5E0524`
        // binding displaced: the backups of ONE OpenZFS volume, at the limit and with the
        // sentence it was published under, and no claim about what AWS publishes under this
        // code (see the module header).
        quota("OpenZFS backups per volume", 500.0)
            .code("L-7D5FDD38")
            .describe("The maximum number of backups per OpenZFS volume."),
        // The HDD storage capacity of the Windows File Server family, under the code the
        // recorded listing binds that plane to. That listing reports no divergence in this
        // row's limit, so the row keeps the value its code has carried; it states no
        // sentence for the row, so it publishes none rather than the ONTAP total SSD
        // capacity plane's, which names no code the listing states and is therefore left to
        // the default-quota-set gap.
        quota("Windows HDD storage capacity", 524_288.0).code("L-84EAF187"),
        // The SSD STORAGE CAPACITY of the OpenZFS family, under the code the recorded
        // listing binds that plane to, named as this service names the same plane of its
        // other families. That listing states neither the plane's capacity nor its sentence,
        // so the row carries the figure and the wording this service publishes for the
        // CLASS — the SSD storage capacity of a family, as the Windows row (`L-E43BDB2E`)
        // carries them — and is replaced the moment its own figure can be sourced. The ONTAP
        // total-SSD-IOPS plane this code had carried names no code the listing states, so it
        // is left to the default-quota-set gap.
        quota("OpenZFS SSD storage capacity", 524_288.0)
            .code("L-88479C21")
            .describe(
                "The maximum amount of SSD storage capacity (in GiB) for all Amazon FSx for \
                 OpenZFS file systems that you can have in this account.",
            ),
        // The STORAGE CAPACITY of the Lustre Persistent_2 deployment, which the recorded
        // listing publishes under this code at the capacity and with the adjustability it
        // states for it, and with the sentence it carries for the row — the one this
        // service words its per-deployment Lustre capacity planes with, which names the
        // deployment in the lower case the service publishes it in.
        quota("Lustre Persistent_2 storage capacity", 100_800.0)
            .code("L-8F1B9C74")
            .describe(
                "The maximum amount of storage capacity (in GiB) that you can configure \
                 for all Amazon FSx for Lustre persistent_2 file systems in this account.",
            ),
        // The total SSD IOPS of the WINDOWS File Server family, under the code the recorded
        // listing binds that plane to, at the IOPS and with the sentence it states for it —
        // a sentence this service words as the total ALLOWED for the family rather than as a
        // maximum number of resources. The ONTAP storage-virtual-machine plane this catalog
        // had served under the code is published under `L-4EDE4065` above, a code that
        // listing shows needs a row.
        quota("Windows total SSD IOPS", 500_000.0)
            .code("L-901C77F5")
            .describe(
                "The total amount of SSD IOPS allowed for all Amazon FSx for Windows File \
                 Server file systems that you can have in this account.",
            ),
        // The FILE-SYSTEM plane of the Lustre persistent_1 deployment, under the code the
        // recorded listing binds it to, with the name, value and sentence that listing
        // carries for it — which it publishes without a closing period. The ONTAP volume
        // plane this catalog had served under the code names no code the listing states,
        // so it is left to the default-quota-set gap.
        quota("Lustre Persistent_1 file systems", 100.0)
            .code("L-9AFA1F09")
            .describe(
                "The maximum number of Amazon FSx for Lustre persistent_1 file systems that \
                 you can create in this account",
            ),
        // The STORAGE CAPACITY of the Lustre scratch deployment, under the code the
        // recorded listing binds that plane to, at the capacity and with the sentence it
        // states for it: a capacity in GiB rather than a count, published with this
        // service's per-deployment capacity sentence. The ONTAP per-volume backup plane
        // this catalog had served under the code names no code the listing states, so it is
        // left to the default-quota-set gap.
        quota("Lustre Scratch storage capacity", 100_800.0)
            .code("L-AD2FC696")
            .describe(
                "The maximum amount of storage capacity (in GiB) that you can configure \
                 for all Amazon FSx for Lustre scratch file systems in this account.",
            ),
        // The provisioned SSD read cache of the Lustre Persistent Intelligent-Tiering
        // deployment, under the code the recorded listing binds that plane to, with the
        // name and value that listing carries for it.
        quota(
            "Lustre Persistent Intelligent-Tiering SSD read cache storage capacity",
            100_800.0,
        )
        .code("L-B7391FCE")
        .describe(
            "The maximum amount of provisioned SSD read cache storage capacity (in GiB) \
             that you can configure for all Amazon FSx for Lustre Intelligent-Tiering \
             file systems in this account.",
        ),
        quota("ONTAP file systems", 100.0)
            .code("L-C28C1403")
            .describe(
                "The maximum number of Amazon FSx for NetApp ONTAP file systems that you \
                 can create in this account.",
            ),
        quota("ONTAP backups", 10_000.0)
            .code("L-C431DBA3")
            .describe(
                "The maximum number of user-initiated backups for all Amazon FSx for NetApp \
                 ONTAP file systems that you can have in this account.",
            ),
        // A COUNT of file systems rather than a capacity: the recorded listing binds
        // this code to the Lustre scratch deployment's file-system plane, so the row is
        // published with that plane's name, unit and value, and with the sentence that
        // listing carries for it — which names the deployment in lower case and counts the
        // file systems an account may CREATE.
        quota("Lustre Scratch file systems", 100.0)
            .code("L-C48231E5")
            .describe(
                "The maximum number of Amazon FSx for Lustre scratch file systems that you \
                 can create in this account.",
            ),
        // The THROUGHPUT capacity of the NetApp ONTAP family, under the code the recorded
        // listing binds that plane to and at the capacity it carries for it: a plain measured
        // quota, so its `Unit` is the catalog's `None` rather than a throughput unit. That
        // listing states no sentence for the row, so it publishes none rather than the
        // OpenZFS per-file-system volume plane's, which names no code the listing states and
        // is therefore left to the default-quota-set gap.
        quota("ONTAP throughput capacity", 10_240.0).code("L-C5F860DD"),
        quota("OpenZFS snapshots per volume", 1000.0)
            .code("L-C8640C82")
            .describe("The maximum number of snapshots per OpenZFS volume."),
        // The user-initiated backups of the LUSTRE family, under the code the recorded
        // listing binds that plane to, with the sentence it carries for the row: a count of
        // the backups an account may HAVE across the family, which this service words with
        // the family named after what the account may have rather than before it. The
        // OpenZFS per-volume backup plane this catalog had served under the code is
        // published under `L-7D5FDD38` above, a code that listing shows needs a row.
        quota("Lustre backups", 500.0)
            .code("L-CD5E0524")
            .describe(
                "The maximum number of user-initiated backups that you can have for all \
                 Amazon FSx for Lustre file systems in this account.",
            ),
        // The user-initiated BACKUPS of the OpenZFS family, under the code the recorded
        // listing binds that plane to and at the limit it carries for it. That listing states
        // no sentence for the row, so it publishes none rather than the Amazon File Cache
        // plane's, which names no code the listing states and is therefore left to the
        // default-quota-set gap.
        quota("OpenZFS backups", 10_000.0).code("L-DD0F7417"),
        quota("File cache total storage capacity", 24_576.0)
            .code("L-E24B4DE4")
            .describe("The maximum total storage capacity of file caches."),
        quota("ONTAP SSD storage capacity", 1_048_576.0)
            .code("L-E2C89679")
            .describe(
                "The maximum amount of SSD storage capacity (in GiB) for all Amazon FSx for \
                 NetApp ONTAP file systems that you can have in this account.",
            ),
        quota("Windows SSD storage capacity", 524_288.0)
            .code("L-E43BDB2E")
            .describe(
                "The maximum amount of SSD storage capacity (in GiB) for all Amazon FSx for \
                 Windows File Server file systems that you can have in this account.",
            ),
        rate("L-E94C1C19", "DescribeFileSystems", 10.0),
        rate("L-FD6F2F22", "CreateFileSystem", 5.0),
        // The THROUGHPUT capacity plane of the Windows File Server family, under the code
        // the recorded listing binds it to: a plain measured quota, so its `Unit` is the
        // catalog's `None` rather than a throughput unit.
        quota("Windows throughput capacity", 10_240.0)
            .code("L-FD89CA8A")
            .describe(
                "The total amount of throughput capacity (in MBps) allowed for all Amazon \
                 FSx for Windows file systems in this account.",
            ),
    ]
}

/// Amazon GameLift's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `gamelift` service code (the
/// "Amazon GameLift quotas" page of its developer guide): the hosting resource planes
/// beside the per-API request rates GameLift publishes for its game-session,
/// matchmaking and fleet APIs. Which `QuotaCode` names which quota, each code's
/// adjustability and the unit of the capacity row come from the recorded default-quota
/// listing of `gamelift`, which binds the code this catalog had published the script
/// plane under to the player-session timeout and the code it had published the
/// matchmaking rule-set plane under to the game servers of one game server group; the
/// script plane and that rule-set plane name no code that listing states, so they are
/// left to the default-quota-set gap.
///
/// That listing also states the quota published under three more codes this catalog had
/// bound to other planes — the STRINGS one string-list matchmaking player attribute may
/// carry (`L-8EBC4E87`), the `NewGameSessionsPerCreator` ceiling of one fleet
/// configuration (`L-3A43EF3C`, with the sentence it carries for that row) and the game
/// session QUEUES of a Region (`L-22451070`, at the limit it states for the plane) — and
/// the sentences of the queue-destination, matchmaking rule-set and player-session
/// planes, which this service words with `allowed` in them (`L-BB62CF1D`, `L-8AE49BBD`,
/// `L-EC03D793`).
///
/// The same listing states the quota published under three further codes this catalog had
/// bound to hosting planes, and each is published below under the code it names: the
/// MATCHMAKING CONFIGURATIONS of a Region (`L-73F6E300`) and the SCRIPTS of a Region
/// (`L-293B0017`), both with the sentence it carries for their row — which it words by the
/// game server scripts the second counts — and the LOCATIONS one fleet may have in a Region
/// (`L-55650DB7`), with the sentence it carries for that row, which words the plane by the
/// locations allowed in any status. It also states
/// that the build CAPACITY (`L-11948650`) is worded by the uploaded GAME builds it counts.
/// The per-location instance plane, the account's game server groups and the
/// matchmaking-configuration row this catalog had carried under `L-293B0017` name no code
/// that listing states, so they are left to the default-quota-set gap rather than published
/// under another quota's code; so are the build plane and the `CreateGameSession` rate the
/// earlier bindings displaced. That listing also states the quota published under four more
/// codes this catalog had bound to per-API rates and to the per-fleet instance plane, each
/// published below under the code it names: the MANAGED EC2 FLEETS of a Region
/// (`L-FDDD1260`), the ATTRIBUTES one matchmaking player may carry (`L-CCBBB4DA`), the
/// `PolicyPeriodInMinutes` ceiling of one fleet configuration (`L-9F9DE0B2`) and the PLAYERS
/// one matchmaking ticket may carry (`L-67477D57`). It states no sentence for the first
/// three, so each publishes none; the rates and the instance plane they displaced name no
/// code it states, so they are left to the default-quota-set gap. It does state the sentence
/// of the per-Region LOCATION plane (`L-55650DB7`), which is published with it below.
///
/// The same listing states the quota published under two further codes this catalog had
/// bound to per-API rates, each published below under the code it names: the SERVER
/// PROCESSES one instance of a fleet may run (`L-C30AA854`, at the limit it states and as
/// NOT adjustable) and the EBS VOLUME of a managed EC2 fleet (`L-BFEEB817`, at the size and
/// in the unit it states). It states the limit and the sentence of the matchmaking-ticket
/// player plane too (`L-67477D57`), so that row carries both rather than keeping the limit
/// its code had carried. The `SearchGameSessions` and `DescribeGameSessionDetails` rates the
/// first two displaced name no code the listing states, so they are left to the
/// default-quota-set gap.
///
/// The listing shows the remaining codes of this table carry
/// quotas other than the ones served here but states neither their names nor their limits
/// or sentences, so each keeps the row it has carried.
pub(super) fn gamelift_quotas() -> Vec<QuotaRow> {
    let rate =
        |code: &str, api: &str, per_second: f64| request_rate(code, "GameLift", api, per_second);
    vec![
        quota("Compute per Anywhere fleet", 100.0)
            .code("L-0536A98D")
            .describe(
                "The maximum number of registered compute resources allowed per Anywhere fleet.",
            ),
        // The BUILD capacity of a Region, beside the script capacity below: the recorded
        // row for this code publishes a size rather than a count, so the row reports the
        // unit that size is published in, and the sentence that row carries counts the
        // uploaded GAME builds the capacity holds.
        quota("Build capacity", 100.0)
            .code("L-11948650")
            .unit("Gigabytes")
            .fixed()
            .describe(
                "The maximum capacity (in gigabytes) available for all uploaded game \
                 builds combined per region. To free storage space, delete unused builds \
                 as needed.",
            ),
        // The game session QUEUES of a Region, under the code the recorded listing binds
        // that plane to, at the limit it states for it and with the sentence this service
        // words its per-Region planes with. The BUILD plane this catalog had served
        // under the code names no code the listing states, so it is left to the
        // default-quota-set gap.
        quota("Game session queues per region", 100.0)
            .code("L-22451070")
            .describe("The maximum number of game session queues allowed per region."),
        // The player-session TIMEOUT: a length of time rather than a count of
        // resources, so the row reports the unit that time is published in. The recorded
        // listing binds this code to that quota.
        quota("Player session timeout", 60.0)
            .code("L-24BE0A39")
            .unit("Seconds")
            .describe(
                "The maximum time (in seconds) for a reserved player session to timeout \
                 pending a valid player connection.",
            ),
        // The SCRIPTS of a Region, under the code the recorded listing binds that plane to,
        // at the limit and with the sentence it states for the row — a sentence that listing
        // words by the game server scripts the plane counts. The matchmaking-configuration
        // row this code had carried names no code that listing states, so it is left to the
        // default-quota-set gap; the account's matchmaking configurations are published
        // under `L-73F6E300` below, the code that listing binds them to.
        quota("Scripts per region", 1000.0)
            .code("L-293B0017")
            .describe("The maximum number of game server scripts allowed per region."),
        // The `NewGameSessionsPerCreator` ceiling of ONE fleet configuration, under the
        // code the recorded listing binds it to, at the limit and with the sentence it
        // states for it: a per-fleet policy ceiling rather than a count of the account's
        // matchmaking configurations, which is published under `L-73F6E300` below.
        quota("Maximum NewGameSessionsPerCreator per fleet configuration", 10.0)
            .code("L-3A43EF3C")
            .describe(
                "The maximum new game sessions per creator allowed in a fleet's resource \
                 policy configuration.",
            ),
        // The GAME SERVER plane of one game server group, which the recorded listing
        // publishes under this code: a count of the servers a group may hold rather than
        // the matchmaking rule-set plane this catalog had served under it, whose own code
        // the listing does not state, so that plane is left to the default-quota-set gap.
        quota("Game servers per game server group", 1000.0)
            .code("L-51AF299A")
            .describe("The maximum number of game servers allowed per game server group."),
        // The LOCATIONS one fleet may have in a Region, under the code the recorded
        // listing binds that plane to, at the limit and with the sentence it states for the
        // row. The account's
        // game server groups this code had carried name no code that listing states, so
        // they are left to the default-quota-set gap.
        quota("Locations in a fleet per region", 10.0)
            .code("L-55650DB7")
            .describe(
                "The maximum number of locations allowed (in any status) in a fleet per \
                 region.",
            ),
        quota("Fleet locations per fleet", 100.0)
            .code("L-593688D9")
            .describe("The maximum number of locations per fleet."),
        // The PLAYERS one matchmaking ticket may carry, under the code the recorded listing
        // binds that plane to, at the limit and with the sentence it states for the row. The
        // per-fleet instance plane this code had carried names no code that listing states,
        // so it is left to the default-quota-set gap.
        quota("Players per matchmaking ticket", 10.0)
            .code("L-67477D57")
            .fixed()
            .describe(
                "The maximum number of players that can be included in a matchmaking \
                 ticket.",
            ),
        // The MATCHMAKING CONFIGURATIONS of a Region, under the code the recorded listing
        // binds that plane to, at the limit and with the sentence it states for the row. The
        // per-location instance plane this catalog had served under the code names no code
        // that listing states, so it is left to the default-quota-set gap.
        quota("Matchmaking configurations per region", 300.0)
            .code("L-73F6E300")
            .describe("The maximum number of matchmaking configurations allowed per region."),
        quota("Matchmaking rule sets per region", 1000.0)
            .code("L-8AE49BBD")
            .describe("The maximum number of matchmaking rule sets allowed per region."),
        quota("Concurrent game session activations per instance", 2.0)
            .code("L-8D885299")
            .describe(
                "The maximum number of game sessions that can be activated at once on an \
                 instance.",
            ),
        // The STRINGS one string-list matchmaking player attribute may carry, under the
        // code the recorded listing binds that plane to, at the limit it states for it and
        // as NOT adjustable: a count of what one attribute may hold rather than a request
        // rate, so it carries neither a window nor an API's call count. Its sentence is the
        // one this service words the string-to-double-map attribute plane below with, for
        // this attribute type. The `CreateGameSession` rate this catalog had served under
        // the code names no code the listing states, so it is left to the
        // default-quota-set gap.
        quota("Strings per string list matchmaking player attribute", 100.0)
            .code("L-8EBC4E87")
            .fixed()
            .describe(
                "The maximum number of strings in a string list (SL) matchmaking player \
                 attribute.",
            ),
        quota("Builds per region", 1000.0)
            .code("L-90D24F1B")
            .describe(
                "The maximum number of game server builds allowed (in any status) per \
                 region.",
            ),
        // The `PolicyPeriodInMinutes` ceiling of ONE fleet configuration, under the code the
        // recorded listing binds it to and at the limit it carries for it — the per-fleet
        // policy ceiling that sits beside `L-3A43EF3C` above. That listing states no
        // sentence for the row, so it publishes none rather than the
        // `StartGameSessionPlacement` rate's; that rate names no code it states, so it is
        // left to the default-quota-set gap.
        quota("Maximum PolicyPeriodInMinutes per fleet configuration", 60.0)
            .code("L-9F9DE0B2"),
        // The matchmaking player attribute whose value is a STRING-TO-DOUBLE MAP, under
        // the code the recorded listing binds that plane to: a count of the pairs one
        // attribute may carry rather than a request rate, which the service publishes
        // with the name and the adjustability that listing carries for it.
        quota(
            "Key-value pairs per string to double map matchmaking player attribute",
            10.0,
        )
        .code("L-A8C1B434")
        .fixed()
        .describe(
            "The maximum number of key-value pairs in a string to double map (SDM) \
             matchmaking player attribute.",
        ),
        // The ALIAS plane of a Region, under the code the recorded listing binds it to,
        // with the value and the sentence that listing carries for it.
        quota("Aliases per region", 100.0)
            .code("L-AED4A06A")
            .describe("The maximum number of aliases allowed per region."),
        // The destination plane of a game session queue, which the recorded listing
        // publishes under this code: a count of resources rather than a request rate, with
        // the sentence that listing carries for it.
        quota("Queue destinations per game session queue", 10.0)
            .code("L-BB62CF1D")
            .describe(
                "The maximum number of queue destinations allowed per game session queue.",
            ),
        // The EBS VOLUME of a managed EC2 fleet, under the code the recorded listing binds
        // that plane to, at the size and in the unit it states for the row: a measured
        // plane rather than the `DescribeGameSessionDetails` rate this catalog had served
        // under the code, so it carries neither a window nor an API's call count, and its
        // sentence names the gigabytes it is published in the way this service's other
        // measured rows do. The displaced rate names no code that listing states, so it is
        // left to the default-quota-set gap.
        quota("Managed EC2 fleet EBS volume", 50.0)
            .code("L-BFEEB817")
            .unit("Gigabytes")
            .describe(
                "The maximum EBS volume size (in gigabytes) allowed per managed EC2 fleet.",
            ),
        // The SERVER PROCESSES one instance of a fleet may run, under the code the recorded
        // listing binds that plane to, at the limit it states for the row and as NOT
        // adjustable: a count of what one instance runs rather than the `SearchGameSessions`
        // rate this catalog had served under the code. Its sentence is this service's
        // `allowed per` voice around the plane's own counted phrase. The displaced rate names
        // no code that listing states, so it is left to the default-quota-set gap.
        quota("Server processes per instance (Server SDK v3 and up)", 50.0)
            .code("L-C30AA854")
            .fixed()
            .describe(
                "The maximum number of server processes allowed per instance (Server SDK \
                 v3 and up).",
            ),
        quota("Custom locations per region", 20.0)
            .code("L-C6F4238C")
            .describe("The maximum number of custom locations allowed per region."),
        // The ATTRIBUTES one matchmaking player may carry, under the code the recorded
        // listing binds that plane to: a count of what one player may hold rather than a
        // request rate, so it carries neither a window nor an API's call count. That listing
        // reports no divergence in the row's limit or adjustability, so both stay as this
        // code has carried them; it states no sentence, so the row publishes none rather
        // than the `UpdateFleetCapacity` rate's, which names no code it states and is
        // therefore left to the default-quota-set gap.
        quota("Player attributes per matchmaking player", 10.0)
            .code("L-CCBBB4DA")
            .fixed(),
        rate("L-E8D8BD94", "DescribeFleetAttributes", 10.0).fixed(),
        // As with the queue-destination row above: a count plane the recorded listing
        // publishes under this code, which it publishes as not adjustable and words by
        // what may JOIN a game session.
        quota("Player sessions per game session", 200.0)
            .code("L-EC03D793")
            .fixed()
            .describe(
                "The maximum number of player sessions that can join a game session.",
            ),
        // A capacity quota measured in GIGABYTES, which AWS publishes as fixed: the
        // unit is part of what the row publishes, so it is never reported as a count.
        quota("Script capacity", 100.0)
            .code("L-ED58E8F8")
            .unit("Gigabytes")
            .fixed()
            .describe(
                "The maximum capacity (in gigabytes) available for all uploaded scripts \
                 combined per region. To free storage space, delete unused builds as \
                 needed.",
            ),
        // The MANAGED EC2 FLEETS of a Region, under the code the recorded listing binds that
        // plane to and at the limit it carries for it: a count of the fleets a Region holds
        // rather than a request rate. That listing states no sentence for the row, so it
        // publishes none rather than the `CreateGameSessionQueue` rate's — and not the
        // per-Region sentence this catalog's other Region planes carry, which is not stated
        // for this row either. That rate names no code it states, so it is left to the
        // default-quota-set gap.
        quota("Managed EC2 fleets per region", 20.0).code("L-FDDD1260"),
    ]
}

/// Amazon S3 Glacier's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `glacier` service code (the
/// "Amazon S3 Glacier quotas" page of its developer guide): the vault plane, the archive
/// and multipart SIZE and COUNT planes, and the provisioned-capacity plane, all of which
/// AWS publishes as not adjustable. Which `QuotaCode` names which quota and the unit and
/// value each size plane is published in come from the recorded default-quota listing of
/// `glacier`, whose rows are limits rather than per-API request rates.
pub(super) fn glacier_quotas() -> Vec<QuotaRow> {
    vec![
        quota("Number of random restore requests.", 35.0)
            .code("L-0D9D2530")
            .fixed()
            .describe("The number of random restore requests per PiB stored per day."),
        quota("Number of vault tags.", 50.0)
            .code("L-153F5D45")
            .fixed()
            .describe("The maximum number of tags that can be applied to a vault."),
        // The part size of a multipart upload, published in GIGABYTES: the unit and the
        // value are one pair, so the row reports AWS's documented maximum part size in
        // the unit AWS declares it in rather than the same magnitude in another.
        quota("Multipart parts size.", 4.0)
            .code("L-4BF4C362")
            .unit("Gigabytes")
            .fixed()
            .describe("The maximum size (in GB) of parts allowed in a multipart upload."),
        // The PART COUNT of a multipart upload, beside the part-size plane above: AWS's
        // documented maximum number of parts per multipart upload (the "Amazon S3
        // Glacier quotas" table), published under the code the recorded listing binds
        // this plane to, in the naming of the service's other count planes.
        quota("Number of multipart parts.", 10_000.0)
            .code("L-982DEA76")
            .fixed()
            .describe("The maximum number of parts allowed in a multipart upload."),
        // The vault plane of an account, which AWS publishes as not adjustable.
        quota("Vaults per account", 1000.0)
            .code("L-D1C67346")
            .fixed()
            .describe("The maximum number of vaults an account can have."),
        // The MINIMUM an archive (or a part of one) may be: the only row of this catalog
        // the recorded listing publishes as a floor rather than a ceiling, so its
        // sentence says so.
        quota("Archive size.", 4.0)
            .code("L-E0D19AD1")
            .unit("Megabytes")
            .fixed()
            .describe("The minimum size (in MB) of an archive (or part)."),
        // The archive SIZE plane published in gigabytes, under the code the recorded
        // listing binds it to: a size rather than a request rate, so it carries neither
        // a window nor an API's call count.
        quota("Archive size in GB.", 40_000.0)
            .code("L-E96017CA")
            .unit("Gigabytes")
            .fixed()
            .describe("The maximum size of an archive."),
        // The provisioned-capacity plane, which the recorded listing publishes under
        // this code.
        quota("Provisioned capacity units", 2.0)
            .code("L-F127DF29")
            .fixed()
            .describe(
                "The maximum number of provisioned capacity units available to purchase \
                 per account.",
            ),
    ]
}

/// AWS Glue's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `glue` service code (the "AWS
/// Glue endpoints and quotas" page of the AWS General Reference): the Data Catalog and
/// job planes beside the per-API request rates Glue publishes for its catalog and job
/// APIs. Which `QuotaCode` names which quota, each code's adjustability, and the unit
/// and description of the rows it states come from the recorded default-quota listing of
/// `glue`, whose Data Catalog rows carry their description in the form
/// `Catalog: <the quota's own name>`.
///
/// That listing states the quota published under each of these codes, and each row below
/// carries that quota's own name, value and sentence: the task DPUs an account may use at
/// once (`L-08F3B322`), the crawler plane of an account (`L-11FA2C1A`), the function plane
/// of one database (`L-1DD415D5`), the trigger plane of an account (`L-F1653A6D`), the
/// column-statistics tasks an account may run at once (`L-3890A802`), the machine-learning
/// TRANSFORMS of an account (`L-04CEE988`), the concurrent task runs of ONE such transform
/// (`L-E15CE20A`), the connection plane of an account (`L-4256D6D2`), the partitions of
/// ONE table (`L-2C3F5401`), the partitions of the whole ACCOUNT (`L-FEBBFA7A`), the spare
/// compute capacity an account may consume at once (`L-096DBB95`), the machine-learning
/// task runs the ACCOUNT may run at once (`L-83A59AA6`), the Data Catalog's global path
/// plane (`L-FB210BD9`), the Data Catalog's global TAG plane (`L-785C1F39`), the
/// development-endpoint plane of an account (`L-DBA56E2F`), its INTEGRATION plane
/// (`L-F1AAB534`, counted per AWS Region for the account), its data-quality-ruleset plane
/// (`L-87F5991C`), the queued job runs of its orchestration plane (`L-A457CBAB`), the
/// connection TYPES of the Data Catalog (`L-F545C262`) and the security configurations of
/// an account (`L-83192DBF`, which that listing publishes as adjustable), the last two with
/// the sentences that listing carries for them.
///
/// The same listing states the quota published under ten codes this catalog had bound to
/// per-API request RATES or to a plane another code publishes, and each is published below
/// under the code it names: the concurrent data quality ruleset evaluation runs of an
/// account (`L-C3952F6C`), its FUNCTIONS (`L-D987EC31`), its DATABASES (`L-F953935E`), its
/// NAMED TAG EXPRESSIONS (`L-EAC30D24`), the table versions of the whole ACCOUNT
/// (`L-337244C9`), the job runs an account may have RUNNING AT ONCE (`L-5E4153CA`), the
/// table versions of ONE table (`L-071ABE08`), the tables of ONE DATABASE (`L-B8497671`),
/// the job runs ONE JOB may have running at once (`L-F574AED9`) and the data processing
/// units of ONE DEVELOPMENT ENDPOINT (`L-76EC689B`). A capacity limit and a throttle rate
/// are different quotas, so the `GetJob`, `GetPartition`, `GetTableVersions`, `UpdateTable`,
/// `GetDatabases` and `UpdateDatabase` rates those bindings displaced name no code that
/// listing states and are left to the default-quota-set gap.
///
/// `L-ACAC12B6` is the same case for the concurrent data quality ruleset RECOMMENDATION
/// runs of an account: that listing states the code publishes that plane, at the limit it
/// carries for it, rather than the `CreateCrawler` rate this catalog had bound to it, so the
/// row carries the plane and the displaced rate, whose own code the listing does not state,
/// is left to the gap. The plane's sentence is not stated, so the row carries the wording
/// this service publishes for the CLASS, as its EVALUATION-run sibling (`L-C3952F6C`)
/// carries it.
///
/// The same listing states the quota published under four further codes this catalog had
/// bound to a per-API rate or to a plane another code publishes, and each is published below
/// under the code it names: the TABLES of the whole account (`L-94D025B7`), the CRAWLERS an
/// account may have running at once (`L-4071B0E3`, with the sentence it states for the row),
/// the WORKFLOWS of an account (`L-7DD7C33A`, at the limit and with the sentence it states
/// for the row, whose own `QuotaName` wording it does not state, so that row keeps the name
/// this catalog has used for the plane) and the JOBS one trigger may fire
/// (`L-EEC98450`, whose limit and adjustability it reports no divergence in, so both stay as
/// that code has carried them). The security-configuration plane `L-4071B0E3` had carried is
/// published under `L-83192DBF`, so it is not published twice; the interactive-session plane
/// and the `BatchGetPartition` and `GetUserDefinedFunction` rates the other three displaced
/// name no code that listing states, so they are left to the default-quota-set gap.
///
/// The quotas this catalog had served under those codes — the workflow and account-wide
/// machine-learning-transform planes, the per-job job-concurrency plane, the
/// schema-version plane, and the `GetTable`, `StartCrawler`, `BatchCreatePartition`,
/// `UpdatePartition`, `UpdateJob`, `GetPartitions`, `StartJobRun`, `CreateTable`,
/// `StartWorkflowRun` and `BatchDeletePartition` call rates — name no code that listing
/// states, so they are published under no code at all rather than served under another
/// quota's.
///
/// The one code a sourced binding VACATED keeps answering a row, as the module header
/// states: `L-2E9FB93F` carries the account SCHEMA plane the sourced `L-76EC689B` binding
/// displaced, at the limit and with the sentence it carried that plane under. That is not a
/// claim that AWS publishes that plane under that code, and it is replaced the moment the
/// quota the code publishes can be sourced: no source available here states that quota's
/// name, limit or sentence, and a code that resolves to nothing would make a quota the
/// service does have look nonexistent, so the row keeps a displaced plane whole rather than
/// mixing one plane's name with another's limit.
pub(super) fn glue_quotas() -> Vec<QuotaRow> {
    let rate = |code: &str, api: &str, per_second: f64| request_rate(code, "Glue", api, per_second);
    vec![
        // The machine-learning TRANSFORMS of an account, under the code the recorded
        // listing binds that plane to and with the name, value and sentence it carries for
        // it. The database plane of an account this catalog had served under the code names
        // no code the listing states, so it is left to the default-quota-set gap.
        quota("Number of machine learning transforms", 100.0)
            .code("L-04CEE988")
            .describe("The maximum number of machine learning transforms for this account."),
        // The table versions of ONE table, under the code the recorded listing binds that
        // plane to and with the name, limit and sentence it carries for it — beside the
        // per-database TABLE plane, which that listing publishes under `L-B8497671` below.
        quota("Max table versions per table", 100_000.0)
            .code("L-071ABE08")
            .describe("The maximum number of table versions per table."),
        // The compute capacity an account may use CONCURRENTLY, measured in data
        // processing units, which the recorded listing publishes under this code: a
        // capacity plane rather than the per-table partition plane this catalog had served
        // under it, which is published under `L-2C3F5401` below.
        quota("Max task DPUs per account", 1000.0)
            .code("L-08F3B322")
            .describe(
                "The maximum compute capacity in data processing units (DPUs) you can use \
                 concurrently in your account.",
            ),
        // The SPARE compute capacity an account may consume at once, measured in data
        // processing units, under the code the recorded listing binds that plane to and with
        // the name, value and sentence it carries for it — a name the service publishes WITH
        // a closing period. The per-table table-version plane this catalog had served under
        // the code names no code the listing states, so it is left to the
        // default-quota-set gap.
        quota(
            "Max spare compute capacity consumed in data processing units (DPUs) per account.",
            4000.0,
        )
        .code("L-096DBB95")
        .describe(
            "The maximum spare compute capacity in data processing units (DPUs) you can use \
             concurrently in your account.",
        ),
        // The CRAWLER plane of an account and the FUNCTION plane of one database, under
        // the codes the recorded listing binds them to and with the names that listing
        // carries for them.
        quota("Number of crawlers per account", 1000.0)
            .code("L-11FA2C1A")
            .describe("The maximum number of crawlers in your account."),
        quota("Max functions per database", 100.0)
            .code("L-1DD415D5")
            .describe("The maximum number of functions per database."),
        // The PARTITIONS of one table, under the code the recorded listing binds that plane
        // to and with the name and sentence it carries for it; the value is the maximum the
        // "AWS Glue endpoints and quotas" table publishes for the plane. The
        // development-endpoint plane this catalog had served under the code names no code
        // the listing states, so it is left to the default-quota-set gap.
        quota("Max partitions per table", 10_000_000.0)
            .code("L-2C3F5401")
            .describe("The maximum number of partitions per table."),
        // A code whose own published quota no source available here states, carrying the
        // plane the sourced `L-76EC689B` binding displaced: the SCHEMAS of an account, at
        // the limit and with the sentence it carried them under. It is not a claim that AWS
        // publishes that plane under this code — see the module header — and it is replaced
        // the moment the quota this code publishes can be sourced.
        quota("Schemas per account", 1000.0)
            .code("L-2E9FB93F")
            .describe("The maximum number of schemas in your account."),
        // The table versions of the whole ACCOUNT, under the code the recorded listing
        // binds that plane to, with the name, limit and sentence it carries for it —
        // beside the per-table table-version plane above. The account-wide concurrent job
        // runs this catalog had served under the code are published under `L-5E4153CA`
        // below, the code that listing binds them to.
        quota("Max table versions per account", 1_000_000.0)
            .code("L-337244C9")
            .describe("The maximum number of table versions in your account."),
        // The COLUMN STATISTICS tasks an account may run at once, under the code the
        // recorded listing binds that plane to, with the name, value and sentence it
        // carries for it. The connection plane this catalog had served under the code is
        // published under `L-4256D6D2` below, the code that listing binds it to.
        quota(
            "Number of column statistics tasks running concurrently per account",
            50.0,
        )
        .code("L-3890A802")
        .describe(
            "The maximum number of column statistics tasks running concurrently in your \
             account.",
        ),
        // The CRAWLERS an account may have running at once, under the code the recorded
        // listing binds that plane to, with the name, limit and sentence it carries for it.
        // The account's security configurations this code had carried are published under
        // `L-83192DBF` below, the code that listing binds them to, so this catalog publishes
        // no second row for them.
        quota("Number of crawlers running concurrently per account", 150.0)
            .code("L-4071B0E3")
            .describe(
                "The maximum number of crawlers running concurrently in your account.",
            ),
        // The CONNECTION plane of an account, under the code the recorded listing binds it
        // to and with the name, value and sentence it carries for it. The workflow plane
        // this catalog had served under the code names no code the listing states, so it is
        // left to the default-quota-set gap.
        quota("Max connection per account", 1000.0)
            .code("L-4256D6D2")
            .describe("The maximum number of connections in your account."),
        // The Data Catalog's global S3 path length limit, published under this code with
        // the catalog's own wording as its description and the name AWS spells it with.
        quota("Global s3 path max length", 2000.0)
            .code("L-4F4B522D")
            .describe("Catalog: global s3 path max length"),
        // The job runs an account may have RUNNING AT ONCE, under the code the recorded
        // listing binds that plane to, with the name, limit and sentence it carries for it:
        // a counted concurrency plane rather than the `UpdateTable` call rate this catalog
        // had served under the code, whose own code that listing does not state, so that
        // rate is left to the default-quota-set gap.
        quota("Max concurrent job runs per account", 2000.0)
            .code("L-5E4153CA")
            .describe("The maximum number of concurrent job runs in your account."),
        quota("Max jobs per account", 2000.0)
            .code("L-611FDDE4")
            .describe("The maximum number of jobs in your account."),
        quota("Schema registries per account", 100.0)
            .code("L-64A88F0A")
            .fixed()
            .describe("The maximum number of schema registries in your account."),
        // The data processing units of ONE DEVELOPMENT ENDPOINT, under the code the recorded
        // listing binds that plane to and with the name, limit and sentence it carries for
        // it — a per-endpoint capacity plane rather than the account schema plane this
        // catalog had served under the code, whose own code that listing does not state.
        quota("Max DPUs per dev endpoint", 50.0)
            .code("L-76EC689B")
            .describe("The maximum number of DPUs in your development endpoint."),
        // The Data Catalog's global TAG plane, under the code the recorded listing binds
        // it to, with the terse `Catalog: …` sentence that listing carries for it. The
        // VALUE is the one the listing publishes under this code: the replay reports this
        // code as diverging on `QuotaName` and `Description` only, so the value served here
        // is the recorded one. The schema-version plane this catalog had served under the
        // code names no code the listing states, so it is left to the default-quota-set
        // gap.
        quota("Global max tags", 10_000.0)
            .code("L-785C1F39")
            .describe("Catalog: global max tags"),
        // The WORKFLOWS of an account, under the code the recorded listing binds that plane
        // to, with the limit and the sentence it states for the row. That listing does not
        // state AWS's own wording for the row's NAME, so the row keeps the name this catalog
        // has used for the plane, marked here: the plane and its published facts are
        // sourced, the string naming it is not.
        quota("Workflows per account", 250.0)
            .code("L-7DD7C33A")
            .describe("The maximum number of workflows in your account."),
        // The SECURITY-CONFIGURATION plane the recorded listing publishes under
        // `L-83192DBF`, with the name, value and adjustability it states for it and the
        // sentence it carries for the row — the possessive voice this service words its
        // counted account planes in.
        quota("Max security configurations per account", 250.0)
            .code("L-83192DBF")
            .describe("The maximum number of security configurations in your account."),
        // The machine-learning task runs the WHOLE ACCOUNT may run at once, beside the
        // per-transform concurrency plane published under `L-E15CE20A`: the recorded listing
        // binds this code to that account-wide plane, so the row carries its name, value and
        // sentence rather than the `BatchCreatePartition` call rate this catalog had served
        // under it, whose own code the listing does not state.
        quota(
            "Total concurrent machine learning task runs for transforms per account",
            30.0,
        )
        .code("L-83A59AA6")
        .describe(
            "The total number of concurrent machine learning transform task runs for machine \
             learning transforms for this account.",
        ),
        // The DATA-QUALITY-RULESET plane of an account, under the code the recorded
        // listing binds it to, with the name, value and sentence it carries for it — a
        // sentence that counts the plane for the account rather than in the possessive
        // voice this catalog's other account planes are worded in. The
        // `BatchDeletePartition` call rate this catalog had served under the code names no
        // code the listing states, so it is left to the default-quota-set gap.
        quota("Max data quality rulesets per account", 1_000_000.0)
            .code("L-87F5991C")
            .describe("The maximum number of data quality rulesets per account."),
        // The TABLES of the whole ACCOUNT, under the code the recorded listing binds that
        // plane to and at the limit it states for it — beside the per-database table plane
        // published under `L-B8497671` below. A counted plane rather than the
        // `BatchGetPartition` call rate this catalog had served under the code, whose own
        // code that listing does not state, so that rate is left to the default-quota-set
        // gap; its sentence is the possessive voice this service words its counted account
        // planes in.
        quota("Max tables per account", 1_000_000.0)
            .code("L-94D025B7")
            .describe("The maximum number of tables in your account."),
        // The in-flight completion requests of an account, whose published sentence the
        // service carries WITHOUT a closing period.
        quota("Maximum number of in-flight completion requests allowed per account", 10.0)
            .code("L-958728D1")
            .describe("The maximum number of in-flight completion requests allowed per account"),
        // The queued job runs of an account's ORCHESTRATION plane, under the code the
        // recorded listing binds it to, with the name, value and sentence it carries for
        // it. The `CreateTable` call rate this catalog had served under the code names no
        // code that listing states, so it is left to the default-quota-set gap.
        quota("Maximum number of queued job runs", 1000.0)
            .code("L-A457CBAB")
            .describe("Orchestration: maximum number of queued job runs"),
        // The DATABASE plane of one Data Catalog, under the code the recorded listing
        // binds it to, with the sentence that listing carries for it.
        quota("Max databases per catalog", 10_000.0)
            .code("L-A57B5BCE")
            .describe("The maximum number of databases per catalog."),
        // The concurrent data quality ruleset RECOMMENDATION runs of an account, under the
        // code the recorded listing binds that plane to and at the limit it states for it: a
        // counted concurrency plane rather than the `CreateCrawler` call rate this catalog
        // had served under it, whose own code that listing does not state, so that rate is
        // left to the default-quota-set gap. Its sentence is the one this service publishes
        // for the CLASS — the concurrent data-quality-ruleset runs of an account, as the
        // EVALUATION-run plane published under `L-C3952F6C` carries it — rather than a
        // wording chosen here.
        quota(
            "Max concurrent data quality ruleset recommendation runs per account",
            25.0,
        )
        .code("L-ACAC12B6")
        .describe(
            "The maximum number of concurrent data quality ruleset recommendation runs in your \
             account.",
        ),
        rate("L-AD871090", "DeleteDatabase", 10.0).fixed(),
        quota(
            "The maximum number of concurrent materialized view refresh task runs.",
            50.0,
        )
        .code("L-B4840D4D")
        .describe("The maximum number of concurrent materialized view refresh task runs."),
        // A SIZE plane of the machine-learning transforms, published in megabytes.
        quota("Label file size", 10.0)
            .code("L-B78896B9")
            .unit("Megabytes")
            .describe(
                "The maximum file size of an individual label file that can be imported.",
            ),
        // The TABLES of one database, under the code the recorded listing binds that plane
        // to and with the name, limit and sentence it carries for it: a counted plane rather
        // than the `GetDatabases` call rate this catalog had served under the code, whose
        // own code that listing does not state, so that rate is left to the
        // default-quota-set gap.
        quota("Max tables per database", 200_000.0)
            .code("L-B8497671")
            .describe("The maximum number of tables per database."),
        // The concurrent DATA QUALITY RULESET EVALUATION RUNS of an account, under the code
        // the recorded listing binds that plane to, with the name and sentence it carries
        // for it and at the limit it publishes under the code: a counted concurrency plane
        // rather than the `GetJob` call rate this catalog had served under it, whose own
        // code the listing does not state, so that rate is left to the default-quota-set
        // gap.
        quota(
            "Max concurrent data quality ruleset evaluation runs per account",
            50.0,
        )
        .code("L-C3952F6C")
        .describe(
            "The maximum number of concurrent data quality ruleset evaluation runs in your \
             account.",
        ),
        // The two rate rows the recorded listing publishes as NOT adjustable.
        rate("L-CB69DFA0", "GetJobRun", 100.0).fixed(),
        // The Data Catalog's administrator plane, published under this code with the
        // catalog's own wording as its description.
        quota("Global maximum administrators", 100.0)
            .code("L-D90AC94B")
            .describe("Catalog: global maximum administrators"),
        // The FUNCTION plane of an ACCOUNT, under the code the recorded listing binds it
        // to, with the name and sentence it carries for it and at the limit it publishes
        // under the code — beside the per-database function plane published under
        // `L-1DD415D5` above. The `GetPartition` call rate this catalog had served under
        // the code names no code the listing states, so it is left to the
        // default-quota-set gap.
        quota("Max functions per account", 100.0)
            .code("L-D987EC31")
            .describe("The maximum number of functions in your account."),
        // The DEVELOPMENT-ENDPOINT plane of an account, under the code the recorded
        // listing binds it to and with the name and value it carries for it — a counted
        // plane rather than the `GetPartitions` call rate this catalog had served under the
        // code, whose own code the listing does not state, so that rate is left to the
        // default-quota-set gap.
        quota("Max development endpoint per account", 25.0)
            .code("L-DBA56E2F")
            .describe("The maximum number of development endpoints in your account."),
        // The concurrent task runs of ONE machine learning transform, under the code the
        // recorded listing binds that plane to and with the name, value and sentence it
        // carries for it: a counted concurrency plane rather than the `GetTable` call rate
        // this catalog had served under the code, whose own code the listing does not
        // state, so that rate is left to the default-quota-set gap.
        quota("Concurrent machine learning task runs per transform", 3.0)
            .code("L-E15CE20A")
            .describe(
                "The maximum number of concurrent task runs per machine learning transform \
                 for this account.",
            ),
        // The Ray compute plane of the account, measured in M-DPUs, under the code the
        // recorded listing binds it to and with the name that listing carries — which
        // the service publishes with a closing period — and which it publishes as not
        // adjustable.
        quota(
            "Concurrent compute capacity for Ray worker instances in M-DPUs per account.",
            50.0,
        )
        .code("L-E6C807E7")
        .fixed()
        .describe(
            "The maximum number of data processing units that can be concurrently used by \
             Ray jobs or interactive sessions in this account. The capacity provided by a \
             Ray worker instance type is measured in memory optimized data processing \
             units (M-DPUs).",
        ),
        // The account's NAMED TAG EXPRESSIONS, under the code the recorded listing binds
        // that plane to, with the name, limit and sentence it carries for it — a sentence
        // this service publishes WITHOUT a closing period and in the singular. The
        // `GetTableVersions` call rate this catalog had served under the code names no code
        // the listing states, so it is left to the default-quota-set gap.
        quota("Max Named Tag Expressions", 25_000.0)
            .code("L-EAC30D24")
            .describe("The maximum number of named tag expression allowed per account"),
        // The JOBS one TRIGGER may fire, under the code the recorded listing binds that
        // plane to: a counted plane rather than the `GetUserDefinedFunction` call rate this
        // catalog had served under the code, whose own code that listing does not state, so
        // that rate is left to the default-quota-set gap. That listing reports no divergence
        // in the row's limit or adjustability, so both stay as this code has carried them,
        // and its sentence is the per-parent form this service words its nested planes with
        // (see `L-1DD415D5`).
        quota("Max jobs per trigger", 50.0)
            .code("L-EEC98450")
            .describe("The maximum number of jobs per trigger."),
        // The TRIGGER plane of an account, under the code the recorded listing binds it
        // to, with the sentence that listing carries for it. The `StartCrawler` rate this
        // catalog had served under the code names no code the listing states, so it is
        // left to the default-quota-set gap.
        quota("Max triggers per account", 1000.0)
            .code("L-F1653A6D")
            .describe("The maximum number of triggers in your account."),
        // The INTEGRATION plane of an account, under the code the recorded listing binds
        // it to, with the name, value and sentence it carries for it — a sentence that
        // counts the plane per AWS REGION for the account. The `StartJobRun` call rate
        // this catalog had served under the code names no code the listing states, so it
        // is left to the default-quota-set gap.
        quota("Number of integrations", 40.0)
            .code("L-F1AAB534")
            .describe("The maximum number of integrations per AWS Region for this account."),
        // The CONNECTION-TYPE plane of the Data Catalog, under the code the recorded
        // listing binds it to, with the name, value and sentence it carries for it — a
        // sentence that counts the plane per AWS REGION for the account. The
        // `StartWorkflowRun` call rate this catalog had served under the code names no code
        // the listing states, so it is left to the default-quota-set gap.
        quota("Number of connection types", 1000.0)
            .code("L-F545C262")
            .describe("The maximum number of connection types per AWS Region for this account."),
        // The job runs ONE JOB may have running at once, under the code the recorded listing
        // binds that plane to and with the name, limit and sentence it carries for it —
        // beside the account-wide job-concurrency plane published under `L-5E4153CA` above.
        // The `UpdateDatabase` call rate this catalog had served under the code names no
        // code that listing states, so it is left to the default-quota-set gap.
        quota("Max concurrent job runs per job", 4000.0)
            .code("L-F574AED9")
            .describe("The maximum number of concurrent job runs for a job."),
        // The DATABASE plane of an ACCOUNT, under the code the recorded listing binds it
        // to, with the name, value and sentence it carries for it — beside the per-catalog
        // database plane published under `L-A57B5BCE` above. The `UpdateTable` call rate
        // this catalog had served under the code names no code that listing states, so it
        // is left to the default-quota-set gap.
        quota("Max databases per account", 10_000.0)
            .code("L-F953935E")
            .describe("The maximum number of databases in your account."),
        // The Data Catalog's global PATH plane, published under this code with the
        // catalog's own terse wording as its description, beside the two catalog planes
        // above. The `UpdatePartition` call rate this catalog had served under the code names
        // no code the recorded listing states, so it is left to the default-quota-set gap.
        quota("Global maximum paths", 30_000.0)
            .code("L-FB210BD9")
            .describe("Catalog: global maximum paths"),
        // The PARTITION plane of the whole ACCOUNT, beside the per-table partition plane
        // published under `L-2C3F5401`: the recorded listing binds this code to the
        // account-wide ceiling, so the row carries its name, value and sentence rather than
        // the `UpdateJob` call rate this catalog had served under it, whose own code the
        // listing does not state.
        quota("Max partitions per account", 20_000_000.0)
            .code("L-FEBBFA7A")
            .describe("The maximum number of partitions in your account."),
    ]
}

/// AWS Ground Station's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `groundstation` service code
/// (the "Ground Station quotas" page of its user guide): the mission-profile, config
/// and dataflow planes a contact is scheduled out of, plus the contact planes
/// themselves — the scheduling limits (how far ahead a contact may be booked, how many
/// contacts and how many minutes may be scheduled, how long one contact may run) beside
/// the per-config-type counters. Which `QuotaCode` names which quota, and the value each
/// is published with, come from the recorded default-quota listing of `groundstation`,
/// which binds the code this catalog had published the antenna-uplink-config plane under
/// to the dataflow endpoints of one endpoint group; that config plane names no code it
/// states, so it is left to the default-quota-set gap.
pub(super) fn groundstation_quotas() -> Vec<QuotaRow> {
    vec![
        // A scheduling WINDOW, published in days rather than as a count of resources, in
        // the wording this service publishes a contact window with.
        quota("Contact Lead Time Maximum", 7.0)
            .code("L-09DEC198")
            .describe("Maximum lead time allowed for scheduling a contact in days"),
        quota("Mission profile limit", 100.0)
            .code("L-5342B9BF")
            .describe("The maximum number of mission profiles allowed."),
        quota("Config limit", 100.0)
            .code("L-5CCF0BC2")
            .describe("The maximum number of configs allowed."),
        // The DATAFLOW ENDPOINT plane of one endpoint group, under the code the recorded
        // listing binds it to, with the value and the sentence that listing carries.
        quota("Dataflow endpoints per group limit", 20.0)
            .code("L-98A63A85")
            .describe("The maximum number of dataflow endpoints per group allowed."),
        quota("Enabled Ephemerides limit", 30.0)
            .code("L-BD84767C")
            .describe(
                "Maximum number of enabled customer-provided ephemerides per satellite.",
            ),
        // A contact DURATION, published in minutes rather than as a count of resources.
        quota("Maximum Contact Duration", 20.0)
            .code("L-CCFDE387")
            .describe("The maximum contact duration permitted in minutes"),
        // The DATAFLOW ENDPOINT GROUP plane, under the code the recorded listing binds
        // it to.
        quota("Dataflow endpoint group limit", 100.0)
            .code("L-D6A1915B")
            .describe("The maximum number of dataflow endpoint groups allowed."),
        quota("Ephemeris Validation limit", 10.0)
            .code("L-DE376FC5")
            .describe(
                "Maximum number of customer-provided ephemerides that be validated \
                 simultaneously.",
            ),
        quota("Scheduled Contacts Limit", 100.0)
            .code("L-DF7B6DEC")
            .describe("Maximum number of scheduled contacts allowed"),
        quota("Scheduled Minutes Limit", 1000.0)
            .code("L-FED20749")
            .describe("The maximum number of scheduled minutes allowed"),
    ]
}

/// Amazon GuardDuty's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `guardduty` service code (the
/// "Quotas" page of its user guide): the detector plane of an account, the member-account
/// planes of an administrator account, and the filter, list and retention planes, which
/// AWS publishes as not adjustable. Which `QuotaCode` names which quota comes from the
/// recorded default-quota listing of `guardduty`, which binds the member-account planes
/// to separate codes for accounts added through AWS Organizations and by invitation, and
/// the trusted-IP-set and threat-intel-set planes to separate codes of their own.
pub(super) fn guardduty_quotas() -> Vec<QuotaRow> {
    vec![
        quota("Threat intel sets", 6.0)
            .code("L-2C0E14B9")
            .fixed()
            .describe(
                "The maximum number of Threat intel sets that you can add per AWS account \
                 per region.",
            ),
        // A RETENTION window, published in days rather than as a count of resources.
        quota("Finding retention period", 90.0)
            .code("L-373487E5")
            .fixed()
            .describe(
                "The maximum number of days a finding is retained. After 90 days findings are \
                 deleted.",
            ),
        quota("Member accounts through AWS Organizations", 50_000.0)
            .code("L-8B0D7135")
            .fixed()
            .describe(
                "Your current AWS Organizations member account quota shows the default \
                 maximum number of member accounts that you can associate with an \
                 administrator through AWS Organizations, including members added by \
                 invitation. The number of GuardDuty member accounts added through AWS \
                 Organizations can't exceed the total member accounts in your organization.",
            ),
        quota("Filters", 100.0)
            .code("L-9ABF7A23")
            .fixed()
            .describe("The maximum number of saved filters per AWS account per region."),
        quota("Trusted IP sets", 1.0)
            .code("L-AFBA2260")
            .fixed()
            .describe(
                "The maximum number of Trusted IP sets that you can add per AWS account \
                 per region.",
            ),
        quota("Member accounts by invitation", 5000.0)
            .code("L-F51A2830")
            .fixed()
            .describe(
                "The maximum number of member accounts that can be associated with a \
                 GuardDuty administrator account by invitation.",
            ),
        quota("Detectors", 1.0)
            .code("L-FA6D6E3D")
            .fixed()
            .describe(
                "The maximum number of detector resources that you can create per AWS \
                 account per region.",
            ),
    ]
}

/// EC2 Image Builder's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `imagebuilder` service code (the
/// "Service quotas" page of the EC2 Image Builder user guide): the pipeline, recipe,
/// component and configuration planes, the component SIZE and workflow parameter planes,
/// and the per-API request rates it publishes for its image APIs. Which `QuotaCode`
/// names which quota and the unit of the size plane come from the recorded default-quota
/// listing of `imagebuilder`, which binds the code this catalog had published the
/// `ListImageRecipes` rate under to the infrastructure-configuration plane, the code it
/// had published the lifecycle-policy plane under to the concurrent resource-state
/// updates of an account, and the code it had published the build-concurrency plane under
/// to the components of one image recipe; that call rate, the lifecycle-policy plane and
/// that build-concurrency plane name no code it states, so they are left to the
/// default-quota-set gap, and so is the code this catalog had served the
/// infrastructure-configuration plane under.
///
/// That listing also states the quota published under four more codes this catalog had
/// bound to other planes, and each is published below under the code it names: the
/// LIFECYCLE POLICIES of an account (`L-6105A4EE`, at the limit and with the sentence it
/// states for the plane), the account's image WORKFLOWS (`L-0DF2752F`, the plane this
/// catalog had published as `Workflows`, under the name the service publishes it with),
/// the DOCKER TEMPLATE size (`L-84F5AB81`, published in KILOBYTES, with the sentence it
/// carries for that row) and the account's COMPONENTS (`L-9B183655`). Every count plane of
/// this service is worded `The maximum number of … that you can create in an account in
/// the current Region.`, which is the sentence those rows carry. The `CreateImagePipeline`
/// and `CreateImageRecipe` rates they displaced name no code it states, so they are left
/// to the default-quota-set gap.
///
/// The same listing states the quota published under four further codes, and each is
/// published below under the code it names: the character length a COMPONENT PARAMETER
/// value may reach (`L-10D22E0D`) and the length an IMAGE WORKFLOW PARAMETER value may
/// reach (`L-A26B27A7`) — lengths in characters rather than counts of resources — the
/// IMAGE PIPELINES of an account (`L-7A0E01E3`, at the limit that listing states for the
/// plane, which is where the plane this catalog had published under `L-10D22E0D` belongs)
/// and the concurrent AMI COPIES of one distribution configuration (`L-69312229`, at the
/// limit that listing states for the plane). The
/// `CreateImage` and `CreateComponent` rates and the per-component version plane those
/// four bindings displaced name no code the listing states, so they are left to the
/// default-quota-set gap rather than published under another quota's code: a character
/// limit, a count of pipelines and a per-second rate are different quotas.
///
/// The same listing states the quota published under two more codes this catalog had bound
/// to an account plane and to a per-API rate, each published below under the code it names:
/// the image WORKFLOWS one image may run (`L-31E5726E`) and the STEPS one image workflow may
/// contain (`L-D9E1BB3C`), each with the sentence it words that plane with; the account's
/// IMAGE plane and the `ListComponents` rate they displaced name no code it states, so both
/// are left to the default-quota-set gap.
///
/// The listing shows the remaining codes of this table carry quotas other than the ones
/// served here but states neither their names nor their limits or sentences, so each keeps
/// the row it has carried.
pub(super) fn imagebuilder_quotas() -> Vec<QuotaRow> {
    vec![
        // The account's image WORKFLOWS, under the code the recorded listing binds that
        // plane to and with the name the service publishes it under — the plane this
        // catalog had published as `Workflows` under `L-6105A4EE`, which the listing binds
        // to the lifecycle policies instead. The IMAGE-PIPELINE plane this code had carried
        // is published under `L-7A0E01E3` below, the code that listing binds it to.
        quota("Image workflows", 1000.0)
            .code("L-0DF2752F")
            .describe(
                "The maximum number of image workflows that you can create in an account in \
                 the current Region.",
            ),
        // The CHARACTER LENGTH a component parameter's value may reach, under the code the
        // recorded listing binds that plane to, at the length and with the sentence it
        // states for it: a measured limit on one value rather than a count of resources,
        // beside the image-workflow parameter length published under `L-A26B27A7` below.
        // The IMAGE-PIPELINE plane this code had carried is published under `L-7A0E01E3`
        // below, at the limit that listing states for it.
        quota("Component parameter length", 1024.0)
            .code("L-10D22E0D")
            .describe(
                "The maximum number of characters that a component parameter value can \
                 contain.",
            ),
        // NOT published here: the code this catalog had served the
        // infrastructure-configuration plane under. That plane is published under
        // L-D9EF98D9 below, the code the listing binds it to, and the listing states no
        // quota this catalog can cite under this one, so it is left to the
        // default-quota-set gap.
        quota("Image recipes", 1000.0)
            .code("L-1DF98342")
            .describe(
                "The maximum number of image recipes that you can create in an account in the \
                 current Region.",
            ),
        // The SIZE of an image workflow, which the service publishes as the size of the
        // workflow's DATA FIELD, in kilobytes rather than as a count of resources.
        quota("Image workflow size", 64.0)
            .code("L-22EAF8F8")
            .unit("Kilobytes")
            .describe("The maximum size of the data field of an image workflow."),
        quota("Container recipes", 1000.0)
            .code("L-28A502FD")
            .describe(
                "The maximum number of container recipes that you can create in an account in \
                 the current Region.",
            ),
        quota("Distribution configurations", 1000.0)
            .code("L-2BAA05D8")
            .describe(
                "The maximum number of distribution configurations that you can create in an \
                 account in the current Region.",
            ),
        // The image WORKFLOWS one image may run, under the code the recorded listing binds
        // that plane to, at the limit and with the sentence it carries for it: a count of
        // what one image may hold rather than the account-wide IMAGE plane this code had
        // carried, which names no code that listing states and is therefore left to the
        // default-quota-set gap.
        quota("Image workflows per image", 10.0)
            .code("L-31E5726E")
            .describe(
                "The maximum number of image workflows that can be associated with a single \
                 image.",
            ),
        // The COMPONENT plane of one image recipe, which the recorded listing publishes
        // under this code: a count of the components a recipe may carry rather than the
        // build-concurrency plane this catalog had served under it, whose own code the
        // listing does not state, so that plane is left to the default-quota-set gap.
        quota("Components per image recipe", 20.0)
            .code("L-59EC76F6")
            .describe(
                "The maximum number of components that can be associated with a single \
                 image recipe.",
            ),
        // The concurrent RESOURCE STATE UPDATES of an account, under the code the recorded
        // listing binds that plane to, with the value and sentence it carries for it. The
        // lifecycle-policy plane this catalog had served under the code names no code the
        // listing states, so it is left to the default-quota-set gap.
        quota("Concurrent resource state update", 50.0)
            .code("L-5E848392")
            .describe(
                "The maximum number of concurrent resource state updates that can be in \
                 progress in this account in the current Region.",
            ),
        // The LIFECYCLE POLICIES of an account, under the code the recorded listing binds
        // that plane to, at the limit and with the sentence it states for it. The workflow
        // plane this catalog had served under the code is published under `L-0DF2752F`
        // above, the code that listing binds it to, under the name the service publishes it
        // with.
        quota("Lifecycle policies", 50.0)
            .code("L-6105A4EE")
            .describe(
                "The maximum number of lifecycle policies that you can create in an account \
                 in the current Region.",
            ),
        // The concurrent AMI COPIES of ONE distribution configuration, under the code the
        // recorded listing binds that plane to, at the limit and with the sentence it carries
        // for the row — a sentence that words the plane by the target accounts a distribution
        // configuration may define. The per-component version plane this code had carried
        // names no code that listing states, so it is left to the default-quota-set gap.
        quota("Concurrent AMI copies per distribution configuration", 50.0)
            .code("L-69312229")
            .describe(
                "The maximum number of target accounts that can be defined for a single \
                 distribution configuration.",
            ),
        // The IMAGE PIPELINES of an account, under the code the recorded listing binds that
        // plane to, at the limit it states for it and with the sentence this service words
        // its count planes with. The `CreateImage` rate this catalog had served under the
        // code names no code the listing states, so it is left to the default-quota-set gap.
        quota("Image pipelines", 75.0)
            .code("L-7A0E01E3")
            .describe(
                "The maximum number of image pipelines that you can create in an account in \
                 the current Region.",
            ),
        // The SIZE of a Docker template, under the code the recorded listing binds that
        // plane to, in the KILOBYTES and at the size it states for it: a measured quota
        // rather than a request rate, so its unit is part of what the row publishes and it
        // carries neither a window nor an API's call count. Its sentence is the one that
        // listing carries for the row, which names the template's data field as the thing
        // measured. The `CreateImagePipeline` rate this catalog had served under the code
        // names no code the listing states, so it is left to the default-quota-set gap.
        quota("Docker template size", 64.0)
            .code("L-84F5AB81")
            .unit("Kilobytes")
            .describe("The maximum size of a Docker template data field."),
        // The COMPONENTS of an account, under the code the recorded listing binds that
        // plane to, at the limit it states for it and with the sentence this service words
        // its count planes with. The `CreateImageRecipe` rate this catalog had served under
        // the code names no code the listing states, so it is left to the default-quota-set
        // gap.
        quota("Components", 1000.0)
            .code("L-9B183655")
            .describe(
                "The maximum number of components that you can create in an account in the \
                 current Region.",
            ),
        // The CHARACTER LENGTH an image workflow parameter's value may reach, under the
        // code the recorded listing binds that plane to, at the length and with the
        // sentence it states for it: the image-workflow half of the parameter-length pair
        // whose component half is published under `L-10D22E0D` above. The `CreateComponent`
        // rate this catalog had served under the code names no code the listing states, so
        // it is left to the default-quota-set gap.
        quota("Image workflow parameter", 1024.0)
            .code("L-A26B27A7")
            .describe(
                "The maximum number of characters that an image workflow parameter value \
                 can contain.",
            ),
        // The parameter plane of a component, which the recorded listing publishes under
        // this code: a count rather than a request rate.
        quota("Parameters per component", 25.0)
            .code("L-A58CFBED")
            .describe("The maximum number of parameters that a single component can contain."),
        // The SSM parameters one distribution configuration may update in a Region,
        // under the code the recorded listing binds that plane to: a count rather than a
        // request rate.
        quota(
            "SSM Parameters updated per distribution configuration Region",
            10.0,
        )
        .code("L-B588F8CA")
        .describe(
            "The maximum number of SSM Parameters that a single distribution configuration \
             can update per Region.",
        ),
        // As above: a concurrency plane the recorded listing publishes under this code.
        quota("Concurrent builds", 100.0)
            .code("L-BA4D191B")
            .describe(
                "The maximum number of concurrent builds that can be in progress in this \
                 account in the current Region.",
            ),
        quota(
            "Launch templates modified per distribution configuration Region",
            5.0,
        )
        .code("L-D5665818")
        .describe(
            "The maximum number of launch templates that a single distribution \
             configuration can modify per Region.",
        ),
        // The payload size of a component, which the service publishes as the size of
        // the component's DATA FIELD, in kilobytes rather than as a count.
        quota("Component size", 64.0)
            .code("L-D5DC1FB3")
            .unit("Kilobytes")
            .describe("The maximum size of the data field of a component."),
        // The STEPS one image workflow may contain, under the code the recorded listing
        // binds that plane to, at the limit and with the sentence it carries for it: a
        // count of what one workflow may hold rather than a request rate, so it carries
        // neither a window nor an API's call count. The `ListComponents` rate this code had
        // carried names no code that listing states and is therefore left to the
        // default-quota-set gap.
        quota("Steps per image workflow", 15.0)
            .code("L-D9E1BB3C")
            .describe("The maximum number of steps that a single image workflow can contain."),
        // The INFRASTRUCTURE CONFIGURATION plane of an account, under the code the
        // recorded listing binds it to, with the value and the sentence that listing
        // carries for it.
        quota("Infrastructure configurations", 1000.0)
            .code("L-D9EF98D9")
            .describe(
                "The maximum number of infrastructure configurations that you can create in \
                 an account in the current Region.",
            ),
        quota("Parameters per image workflow", 25.0)
            .code("L-E49825CC")
            .describe(
                "The maximum number of parameters that a single image workflow can contain.",
            ),
    ]
}

/// AWS Lambda's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `lambda` service code — the
/// quota names, default values, units and adjustability of the "Lambda quotas" page —
/// and the recorded applied-quota listing of that code for WHICH `QuotaCode` names
/// which quota and for the `Description` each carries. A `QuotaCode` IDENTIFIES one
/// quota, so a row claims AWS's code only where the recorded response for that pair
/// says which quota the code names; every other row takes the descriptive code
/// ([`super::descriptive_quota_code`]) rather than a pairing this catalog would be
/// guessing at.
///
/// The rows are in the order the service reports them, which is the order a recorded
/// listing of this service carries: the quotas AWS's own codes name — its API rates,
/// its MicroVM quotas and its per-execution-environment throughput — first, then the
/// function-shape quotas whose codes this catalog derives.
pub(super) fn lambda_quotas() -> Vec<QuotaRow> {
    vec![
        // Most of the API request-rate quotas AWS publishes as not adjustable, each
        // with its own `Period`: so many requests per second.
        quota(
            "Rate of control plane API requests (excludes invocation, GetFunction, \
             and GetPolicy requests)",
            15.0,
        )
        .code("L-B2AA0F47")
        .fixed()
        .period(1, "SECOND")
        .describe(
            "The maximum number of API requests per second (excluding invocation, \
             GetFunction, and GetPolicy requests).",
        ),
        // Lambda builds a MicroVM image before it can run one, and publishes
        // how many of those builds may be in flight: a `Count`, adjustable,
        // over the one-second window this row carries.
        quota("Number of concurrent MicroVM image builds", 10.0)
            .code("L-72E0D058")
            .unit("Count")
            .describe("Number of concurrent MicroVM image builds per account per region"),
        // The capacity-provider control plane is rate limited over ALL of its
        // write APIs together, which is what this quota's own description
        // says, so the limit is one combined requests-per-second figure.
        quota("Rate of capacity provider write API requests", 1.0)
            .code("L-F55076EC")
            .fixed()
            .period(1, "SECOND")
            .describe(
                "The maximum combined rate (requests per second) for all capacity \
                 provider write APIs.",
            ),
        // A durable execution reports a completed callback through this API;
        // AWS publishes its rate as adjustable and counted in plain requests.
        quota("Rate of SendDurableExecutionCallbackSuccess API requests", 6000.0)
            .code("L-B82A30EA")
            .describe(&api_rate_description("SendDurableExecutionCallbackSuccess")),
        // The burst allowance of the MicroVM resume API, which AWS publishes beside
        // that API's sustained rate as a quota of its own.
        quota("Burst rate of ResumeMicrovm API requests", 5.0)
            .code("L-25EEC0A4")
            .describe(&api_burst_rate_description("ResumeMicrovm")),
        quota("Rate of GetPolicy API requests", 15.0)
            .code("L-4273958C")
            .fixed()
            .period(1, "SECOND")
            .describe(&api_rate_description("GetPolicy")),
        // How long one MicroVM may run: published in hours, and not adjustable.
        quota("Max Execution Duration of a MicroVM (in Hours)", 8.0)
            .code("L-B430C318")
            .fixed()
            .describe("The maximum execution duration of a MicroVM (in Hours)."),
        // How much network bandwidth ONE execution environment may sustain, which AWS
        // publishes in megabits per second and as adjustable: a throughput quota rather
        // than a count, so it carries that unit and no rate window.
        quota("Network bandwidth per execution environment", 625.0)
            .code("L-14320ECE")
            .unit("Megabits/Second")
            .describe(
                "The maximum sustained network bandwidth, in megabits per second, for a \
                 Lambda function's execution environment that is not attached to a VPC.",
            ),
        // The rate of the API a client reads a durable execution's history through,
        // which AWS publishes as adjustable and counted in plain requests.
        quota("Rate of GetDurableExecutionHistory API requests", 15.0)
            .code("L-BA29C22B")
            .describe(&api_rate_description("GetDurableExecutionHistory")),
        // The published function-shape quotas. AWS's `QuotaCode`s for them are
        // NOT in this catalog: the codes it used to carry on these rows are
        // AWS's codes for other quotas of this service, so each row takes its
        // derived code instead of asserting a pairing nothing here can source.
        quota("Function layers", 5.0)
            .fixed()
            .describe("The maximum number of layers that a function can use."),
        quota("Environment variable size", 4.0)
            .unit("Kilobytes")
            .fixed()
            .describe("The maximum total size of the environment variables of a function."),
        quota("Function resource-based policy", 20.0)
            .unit("Kilobytes")
            .fixed()
            .describe("The maximum size of the resource-based policy of a function."),
        quota("Invocation payload (synchronous)", 6.0)
            .unit("Megabytes")
            .fixed()
            .describe(
                "The maximum size of the request and response payload of a \
                 synchronous invocation.",
            ),
        quota("Invocation payload (asynchronous)", 256.0)
            .unit("Kilobytes")
            .fixed()
            .describe("The maximum size of the event payload of an asynchronous invocation."),
        quota("Function timeout", 900.0)
            .unit("Seconds")
            .fixed()
            .describe(
                "The maximum amount of time that a function can run before Lambda \
                 stops it.",
            ),
        quota("Rate of GetFunction API requests", 100.0)
            .fixed()
            .period(1, "SECOND")
            .describe(&api_rate_description("GetFunction")),
        quota("Function and layer storage", 75.0)
            .code("L-2ACBD22F")
            .unit("Gigabytes")
            .describe(
                "The maximum total storage for the .zip deployment packages and layers \
                 of this account in this Region.",
            ),
        quota("Concurrent executions", 1000.0)
            .code("L-B99A9384")
            .describe(
                "The maximum number of function invocations that can run concurrently \
                 in this Region.",
            )
            .metric(usage_metric(
                "Lambda",
                &[
                    ("Class", "None"),
                    ("Resource", "ConcurrentExecutions"),
                    ("Type", "Resource"),
                ],
            )),
        quota("Elastic network interfaces per VPC", 250.0).describe(
            "The maximum number of elastic network interfaces that the functions of \
             this account can attach to one VPC.",
        ),
        // The rest of the quotas the AWS Lambda quotas page publishes, with
        // the names, values and units it publishes for them. None of them carries
        // AWS's own `QuotaCode` here, so each takes its descriptive one.
        //
        // Their `Description`s are this catalog's own wording — the quotas
        // page publishes the limit, not a Service Quotas description string —
        // so a later fidelity pass that gets AWS's text should replace them.
        quota("Function memory allocation", 10240.0)
            .unit("Megabytes")
            .fixed()
            .describe("The maximum memory that can be allocated to a function."),
        quota("Deployment package size (direct upload)", 50.0)
            .unit("Megabytes")
            .fixed()
            .describe(
                "The maximum size of a .zip deployment package uploaded directly to \
                 Lambda.",
            ),
        quota("Deployment package size (unzipped, including layers)", 250.0)
            .unit("Megabytes")
            .fixed()
            .describe(
                "The maximum unzipped size of a function's deployment package and its \
                 layers.",
            ),
        quota("Container image code package size", 10.0)
            .unit("Gigabytes")
            .fixed()
            .describe("The maximum size of a container image deployment package."),
        quota("/tmp directory storage", 512.0)
            .unit("Megabytes")
            .fixed()
            .describe(
                "The ephemeral storage a function's /tmp directory holds unless the \
                 function configures more.",
            ),
        quota("File descriptors", 1024.0).fixed().describe(
            "The maximum number of file descriptors one execution environment can \
             hold open.",
        ),
        quota("Execution processes/threads", 1024.0).fixed().describe(
            "The maximum number of processes and threads one execution environment \
             can run.",
        ),
        // The AWS Lambda quotas page publishes this one as a rate over a TEN
        // SECOND window ("1,000 execution environment instances every 10
        // seconds"), which is the `Period` it carries.
        quota("Concurrency scaling rate", 1000.0)
            .fixed()
            .period(10, "SECOND")
            .describe("The rate at which a function can add execution environment instances."),
        quota("Maximum event age", 21600.0)
            .unit("Seconds")
            .fixed()
            .describe(
                "The longest an asynchronous invocation request stays in the event \
                 queue before Lambda discards it.",
            ),
        quota("Retry attempts for asynchronous invocation", 2.0)
            .fixed()
            .describe(
                "The maximum number of times Lambda retries an asynchronous invocation \
                 whose function returned an error.",
            ),
        quota("Test events (console editor)", 10.0)
            .fixed()
            .describe("The maximum number of saved test events per function."),
    ]
}

/// The `AWS/Usage` display name Amazon Redshift Serverless publishes its resource counts
/// under, which is the `Service` dimension of every metered row of that catalog.
const REDSHIFT_SERVERLESS_USAGE_SERVICE: &str = "RedshiftServerless";

/// Amazon Redshift Serverless's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `redshift-serverless` service
/// code (the "Quotas for Amazon Redshift Serverless" page of the Amazon Redshift
/// Management Guide), and the recorded default-quota listing of that code for which
/// `QuotaCode` names which quota, for the sentence published under each, for the
/// `Count` unit its resource planes are published in and for the `AWS/Usage`
/// `ResourceCount` series each plane is metered on.
pub(super) fn redshift_serverless_quotas() -> Vec<QuotaRow> {
    vec![
        quota("Redshift Processing Units (RPUs)", 3200.0)
            .code("L-1854027F")
            .unit("Count")
            .metric(usage_metric(
                REDSHIFT_SERVERLESS_USAGE_SERVICE,
                &[
                    ("Class", "None"),
                    ("Resource", "RedshiftProcessingUnit"),
                    ("Type", "Resource"),
                ],
            ))
            .describe(
                "The default number of Redshift Processing Units (RPUs) that are allocated \
                 for an account.",
            ),
        quota("Serverless Workgroups", 25.0)
            .code("L-51089E7F")
            .unit("Count")
            .metric(usage_metric(
                REDSHIFT_SERVERLESS_USAGE_SERVICE,
                &[
                    ("Class", "None"),
                    ("Resource", "ServerlessWorkgroup"),
                    ("Type", "Resource"),
                ],
            ))
            .describe(
                "The default number of Redshift Serverless Workgroups that are allowed in an \
                 account.",
            ),
        // The namespace plane, metered like the two rows above: every row of this
        // service publishes the series its usage is counted on as the SINGULAR name of
        // ONE resource of the plane, and words the limit as the number the account is
        // allowed or allocated BY DEFAULT.
        quota("Serverless Namespaces", 25.0)
            .code("L-96772D74")
            .unit("Count")
            .metric(usage_metric(
                REDSHIFT_SERVERLESS_USAGE_SERVICE,
                &[
                    ("Class", "None"),
                    ("Resource", "ServerlessNamespace"),
                    ("Type", "Resource"),
                ],
            ))
            .describe(
                "The default number of Redshift Serverless Namespaces that are allowed in an \
                 account.",
            ),
    ]
}

/// AWS Directory Service's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `ds` service code (the "AWS
/// Directory Service quotas" page of its Administration Guide) for each quota's
/// published name, default value and adjustability, and the recorded default-quota
/// listing of that code for which `QuotaCode` names which quota. The service
/// publishes one directory plane per directory TYPE, beside the manual-snapshot plane
/// of each type it snapshots and the domain-controller plane of a managed directory.
pub(super) fn ds_quotas() -> Vec<QuotaRow> {
    vec![
        // A directory plane of one directory TYPE: the sentence names the Region the
        // directories are created in, and no account, which is how the service words
        // the whole class.
        quota("AD Connector directories", 10.0)
            .code("L-092080C3")
            .describe(
                "The maximum number of AD Connector directories that you can create in the \
                 current Region.",
            ),
        // The domain-controller plane of a managed directory: counted inside ONE
        // directory, so its sentence names the directory the controllers are added to
        // rather than a Region, and the service publishes it as adjustable.
        quota("AWS Managed Microsoft AD domain controllers", 20.0)
            .code("L-25146888")
            .describe(
                "The maximum number of domain controllers that you can add to your AWS \
                 Managed Microsoft AD directory.",
            ),
        quota("Simple AD directories", 10.0)
            .code("L-5B5620DE")
            .describe(
                "The maximum number of Simple AD directories that you can create in the \
                 current Region.",
            ),
        // The two manual-snapshot planes, which AWS publishes as NOT adjustable: a
        // directory's snapshot allowance is fixed, so no increase can be requested
        // for it.
        quota("AWS Managed Microsoft AD manual snapshots", 5.0)
            .code("L-92A19B29")
            .fixed()
            .describe(
                "The maximum number of manual snapshots that you can take for your AWS \
                 Managed Microsoft AD directory.",
            ),
        quota("Simple AD manual snapshots", 5.0)
            .code("L-A18F1612")
            .fixed()
            .describe(
                "The maximum number of manual snapshots that you can take for your Simple AD \
                 directory.",
            ),
        quota("AWS Managed Microsoft AD directories", 20.0)
            .code("L-EF86B739")
            .describe(
                "The maximum number of AWS Managed Microsoft AD directories that you can \
                 create in the current region.",
            ),
    ]
}

/// A `UsageMetric` in the `AWS/Usage` namespace, the one Service Quotas reports for
/// a quota CloudWatch publishes usage for.
///
/// Every `AWS/Usage` metric carries the `Service` the usage belongs to beside the
/// dimensions the caller names, so that one is added here rather than at each call
/// site; `metric_name` and `statistic` are what distinguish a resource count from a
/// call count.
///
/// `usage_service_name` is the service's DISPLAY name as `AWS/Usage` publishes it
/// (`Certificate Manager`, `Kinesis Data Streams`), never its SDK/model id or its
/// `ServiceCode`: the dimension value is the key a client puts in a
/// `GetMetricData`/`GetMetricStatistics` query, so a metric built from the id selects
/// no data at all. For a few services the two spellings coincide (`EC2`, `Lambda`,
/// `DynamoDB`), and that is the published name rather than the id leaking in.
pub(super) fn aws_usage_metric(
    metric_name: &str,
    statistic: &str,
    usage_service_name: &str,
    dimensions: &[(&str, &str)],
) -> MetricInfo {
    let mut metric_dimensions = std::collections::HashMap::new();
    metric_dimensions.insert("Service".to_string(), usage_service_name.to_string());
    for (name, value) in dimensions {
        metric_dimensions.insert((*name).to_string(), (*value).to_string());
    }
    MetricInfo {
        metric_namespace: Some("AWS/Usage".to_string()),
        metric_name: Some(metric_name.to_string()),
        metric_dimensions: Some(metric_dimensions),
        metric_statistic_recommendation: Some(statistic.to_string()),
    }
}

/// The `UsageMetric` of a quota counted as a number of RESOURCES in use: the largest
/// count seen over the metric's period is the one that matters, so `Maximum` is the
/// statistic recommended for it.
pub(super) fn usage_metric(usage_service_name: &str, dimensions: &[(&str, &str)]) -> MetricInfo {
    aws_usage_metric("ResourceCount", "Maximum", usage_service_name, dimensions)
}

/// The `AWS/Usage` metric CloudWatch publishes the account's VPC count under, which is
/// the usage metric of the `VPCs per Region` quota.
///
/// The VPC resource counts CloudWatch publishes sit under the EC2 service dimension —
/// VPC is served by the EC2 API — which is the dimension the recorded response for that
/// quota carries. `Resource` is the dimension VALUE a client queries usage with, so it
/// is the one CloudWatch publishes the count under (`VPCsPerRegion`), not the resource
/// type.
///
/// It is the one construction of that metric, so the catalog row and the usage reading
/// that fills it in (`usage::measure`) cannot disagree about it.
pub(crate) fn vpcs_per_region_usage_metric() -> MetricInfo {
    usage_metric(
        "EC2",
        &[
            ("Class", "None"),
            ("Resource", "VPCsPerRegion"),
            ("Type", "Resource"),
        ],
    )
}

/// The `AWS/Usage` display name Amazon SES publishes its usage under, which is the
/// `Service` dimension of every metered SES quota.
pub(super) const SES_USAGE_SERVICE: &str = "SES";

/// The `UsageMetric` of the Amazon SES per-second sending rate.
///
/// SES publishes the messages it accepted for an account in its OWN metric namespace
/// rather than in `AWS/Usage`, under one metric that needs no dimension to identify
/// the series the rate is measured on, so the metric carries the EMPTY dimension map
/// the model's `@length 0..10` allows. Its statistic is `Sum`, because a rate is the
/// messages ADDED UP over the window.
pub(super) fn ses_send_metric() -> MetricInfo {
    MetricInfo {
        metric_namespace: Some("AWS/SES".to_string()),
        metric_name: Some("Send".to_string()),
        metric_dimensions: Some(std::collections::HashMap::new()),
        metric_statistic_recommendation: Some("Sum".to_string()),
    }
}

/// The `UsageMetric` of an API REQUEST-RATE quota: the `AWS/Usage` `CallCount`
/// metric of one API.
///
/// `AWS/Usage` identifies a call count by the usage `Type` (`API` for a call count,
/// against `Resource` for a resource count), the `Resource` the count is published
/// under (the API's own name) and the `Class` of usage (`None` where the service
/// publishes no class), beside the `Service` every `AWS/Usage` metric carries. Its
/// statistic is `Sum`, because a rate is the calls ADDED UP over the quota's
/// `Period`, not the largest one seen in it.
pub(super) fn call_count_metric(usage_service_name: &str, api_name: &str) -> MetricInfo {
    aws_usage_metric(
        "CallCount",
        "Sum",
        usage_service_name,
        &[
            ("Class", "None"),
            ("Resource", api_name),
            ("Type", "API"),
        ],
    )
}

// AWS KMS's per-operation request-rate class and the rows that use it live in the `kms`
// module beside this service's other published rows, and Amazon CloudWatch's in the
// `monitoring` module beside its own.
