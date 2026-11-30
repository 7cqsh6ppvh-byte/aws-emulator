// SPDX-License-Identifier: CC0-1.0

//! The ACCOUNT CONFIGURATION slice of this service's state.
//!
//! One file for the whole slice — the record, its bound, the KMS key ARN shape
//! it accepts and the store's methods — so the slice can be read, and merged, on
//! its own, exactly as the [`super::alarm_template_groups`] slice is. The store
//! itself is the `account_configurations` member of
//! [`ComAmazonawsMedialiveMedialiveStore`] in the parent module.
//!
//! There is no resource to mint here and none to delete: an account always HAS a
//! configuration, so `DescribeAccountConfiguration` answers for an account that
//! has configured nothing yet with the configuration it has rather than a 404,
//! and `UpdateAccountConfiguration` — whose request is "List of account
//! configuration parameters to update" (`smithy_query(query="shape",
//! shape="UpdateAccountConfigurationRequest")`) — changes the parameters the
//! request carries and leaves the ones it omits exactly as they stood.
//!
//! `KmsKeyId` carries the key MediaLive encrypts with — "Specify the ARN of a
//! KMS key that you have created. Or leave blank to use the key that MediaLive
//! creates and manages for you" — so a BLANK value is not "no key": it is the
//! account asking for the key the SERVICE creates and manages for it. The slice
//! therefore keeps two projections of one record:
//!
//! * [`ComAmazonawsMedialiveMedialiveStore::account_configuration`] — the
//!   parameters the account has CONFIGURED, which is what the write answers
//!   with: the customer-managed key it stored, and no member at all where the
//!   account pinned none of its own.
//! * [`account_configuration_in_use`] — the key MediaLive IS encrypting this
//!   account's features with, which is what a read answers with: the configured
//!   customer-managed key, or — where the account configured none — this
//!   service's Amazon Web Services managed key, which is a KMS key and is
//!   therefore ASKED of this emulator's own KMS ([`managed_kms_key_arn`]). A
//!   read therefore names a key, and blanking the setting hands the account back
//!   to the managed key rather than to no key at all.
//!
//! The store keeps a record only for a region where a customer-managed key was
//! configured; the managed key is none of this slice's state — it is KMS's key,
//! and KMS is where it is asked for and where a caller resolves it.
//!
//! The configuration is held PER REGION, keyed by the region the request was
//! signed for ([`super::request_region`]): MediaLive is a regional service, so
//! each regional endpoint answers for the account's configuration in its own
//! region, and configuring a key through one endpoint is not visible through
//! another. It is keyed on the STORE rather than held inside a region's
//! resource partition because it is the account's settings and not a resource,
//! so the bound below is on the configurations the whole store keeps.

use crate::ops::types::AccountConfiguration;

use super::ComAmazonawsMedialiveMedialiveStore;

/// The most regions this emulator keeps an account configuration for.
///
/// A ceiling on the whole store, not a quota of AWS's: the key is the region a
/// request was signed for, which the caller chooses, so the bound is what stops
/// an update loop over made-up region names from growing the emulator's heap
/// without limit. `UpdateAccountConfiguration` models
/// `TooManyRequestsException`, which is that refusal once the store is full. It
/// is set well above the number of regions MediaLive is offered in, so no
/// sequence of real regional endpoints can reach it.
pub const MAX_ACCOUNT_CONFIGURATION_REGIONS: usize = 64;

/// The account's MediaLive configuration in one region, as
/// `UpdateAccountConfiguration` left it.
///
/// A record exists only once an update has set something in that region; a
/// region without one reads as [`AccountConfigurationRecord::default`], which is
/// the configuration of an account that has configured nothing of its own.
#[derive(Debug, Clone, Default)]
pub struct AccountConfigurationRecord {
    /// The customer-managed KMS key this account's MediaLive features encrypt
    /// with, as `AccountConfiguration$KmsKeyId` carries it.
    ///
    /// `None` is "no CUSTOMER-managed key", which is what the member documents as
    /// the meaning of a BLANK value: "Specify the ARN of a KMS key that you have
    /// created. Or leave blank to use the key that MediaLive creates and manages
    /// for you". So a blank update is stored as `None` rather than as an empty
    /// string, and the key in use for a region with no customer key is this
    /// service's Amazon Web Services managed key
    /// ([`account_configuration_in_use`]).
    pub kms_key_id: Option<String>,
}

impl AccountConfigurationRecord {
    /// Whether this record holds no setting at all, which is indistinguishable
    /// from the account holding no record for the region: both read as the
    /// configuration of an account with no customer-managed key, so a record in
    /// this state is dropped rather than kept (and so it holds none of the
    /// store's bounded room). `KmsKeyId` is the whole of the configuration the
    /// model declares today; a member added to `AccountConfiguration` later joins
    /// this check.
    fn is_unset(&self) -> bool {
        self.kms_key_id.is_none()
    }
}

impl ComAmazonawsMedialiveMedialiveStore {
    /// The parameters the account has CONFIGURED in `region`, as the modelled
    /// shape, which is what the write that applied them answers with.
    ///
    /// `KmsKeyId` is reported exactly as the last update that set one left it,
    /// byte for byte, and is ABSENT where no update has set one: this projection
    /// is the account's own CONFIGURATION — the parameters it pinned — so an
    /// account that pinned no key of its own is reported as having pinned none,
    /// and the key the service manages on its behalf is not substituted for the
    /// choice it did not make. What MediaLive then encrypts with is
    /// [`account_configuration_in_use`].
    pub fn account_configuration(&self, region: &str) -> AccountConfiguration {
        AccountConfiguration {
            kms_key_id: self.configured_kms_key_id(region),
        }
    }

    /// The customer-managed key the account has configured in `region`, if it has
    /// configured one. The one read of the stored record, so both the projection
    /// above and the key in use ([`account_configuration_in_use`]) report the
    /// same stored string.
    fn configured_kms_key_id(&self, region: &str) -> Option<String> {
        self.account_configurations
            .get(region)
            .and_then(|record| record.kms_key_id.clone())
    }

    /// Whether `region` has no configuration record yet AND the store is already
    /// holding [`MAX_ACCOUNT_CONFIGURATION_REGIONS`] of them, so an update that
    /// would have to add one must refuse instead.
    ///
    /// A region the store already holds a record for is never refused: changing
    /// a configuration that exists adds nothing to the store.
    pub fn account_configurations_full(&self, region: &str) -> bool {
        !self.account_configurations.contains_key(region)
            && self.account_configurations.len() >= MAX_ACCOUNT_CONFIGURATION_REGIONS
    }

    /// Apply the parameters `requested` carries to the account's configuration in
    /// `region` and answer the configuration that results.
    ///
    /// PARTIAL, because the request is "List of account configuration parameters
    /// to update": a parameter the request supplies replaces the stored one, a
    /// parameter it omits — and a request that carries no `AccountConfiguration`
    /// at all — leaves the stored value alone. A supplied BLANK `KmsKeyId` is a
    /// value and not an omission: it clears the customer-managed key, which is
    /// the member's documented way of asking for the key MediaLive manages, so
    /// the account then has no customer-managed key configured and the key in use
    /// is the managed one again.
    ///
    /// The write and the read-back are one step in the store, so what the update
    /// answers is the configuration it committed.
    pub fn update_account_configuration(
        &mut self,
        region: &str,
        requested: Option<&AccountConfiguration>,
    ) -> AccountConfiguration {
        let requested_kms_key_id = requested.and_then(|config| config.kms_key_id.as_deref());
        if let Some(kms_key_id) = requested_kms_key_id {
            let record = self
                .account_configurations
                .entry(region.to_string())
                .or_default();
            record.kms_key_id = if kms_key_id.is_empty() {
                None
            } else {
                Some(kms_key_id.to_string())
            };
            // A record with nothing set reads exactly as no record, so it is
            // dropped instead of kept: clearing the customer-managed key gives
            // the region's slot in the bounded store back rather than holding it
            // for a configuration that pins nothing.
            if record.is_unset() {
                self.account_configurations.remove(region);
            }
        }
        self.account_configuration(region)
    }
}

/// The configuration MediaLive is RUNNING on in `region`: the key it encrypts
/// this account's key-encrypted features with.
///
/// What every REPORT of the account's configuration answers with, as against the
/// parameters the account configured
/// ([`ComAmazonawsMedialiveMedialiveStore::account_configuration`], which is
/// `configured`). `KmsKeyId` is "the KMS key to use for all features that use key
/// encryption", and an account that configures none has not turned that
/// encryption off — it has left MediaLive to "use the key that MediaLive creates
/// and manages for you" — so the member names the configured customer-managed key
/// where there is one and this service's Amazon Web Services managed key, as KMS
/// answers for it ([`managed_kms_key_arn`]), where there is not.
///
/// `configured` is read from this service's own store before this is called, and
/// the managed key is a call into this emulator's own KMS, so no store of this
/// service is held while KMS answers — exactly as a channel's role is resolved
/// against IAM with no store held.
pub async fn account_configuration_in_use(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    configured: AccountConfiguration,
) -> AccountConfiguration {
    if configured.kms_key_id.is_some() {
        return configured;
    }
    AccountConfiguration {
        kms_key_id: managed_kms_key_arn(ctx, region).await,
    }
}

/// The AWS service segment of a KMS key's ARN.
const KMS_SERVICE: &str = "kms";

/// The alias KMS holds the Amazon Web Services managed key of THIS service under:
/// "You can recognize Amazon Web Services aliases because their names have the
/// format `aws/<service-name>`"
/// (`smithy_query(query="doc",shape="ListAliases",
/// model_path="services/service-com-amazonaws-kms-trentservice/smithy-model/com-amazonaws-kms-trentservice.json")`),
/// and this service's name in an ARN and in its signing name is `medialive`.
pub const MANAGED_KEY_ALIAS: &str = "alias/aws/medialive";

/// The ARN of the key MediaLive encrypts `region`'s key-encrypted features with
/// while the account has configured none of its own — "the key that MediaLive
/// creates and manages for you" (`smithy_query(query="doc",
/// shape="AccountConfiguration", member="KmsKeyId")`).
///
/// KMS's OWN answer, never a key this service invents: the managed key of a
/// service is a KMS key like any other, so this ASKS KMS for it — over the
/// emulator's own in-process transport, the way this crate resolves a channel's
/// role against IAM ([`::service_common::kms_key::kms_client`]) — and reports the
/// ARN the key's own `kms:DescribeKey` answers with. A caller handed that ARN
/// resolves it at KMS exactly as this did.
///
/// It is asked for by the PREDEFINED alias above, which is how KMS publishes a
/// service's managed key: such an alias exists in every account and Region with
/// no key until something asks for it, and the asking is what gives it one — "In
/// general, DescribeKey is a non-mutating operation. It returns data about KMS
/// keys, but doesn't change them. However, Amazon Web Services services use
/// DescribeKey to create Amazon Web Services managed keys from a predefined
/// Amazon Web Services alias with no key ID"
/// (`smithy_query(query="doc",shape="DescribeKeyRequest",member="KeyId")` of the
/// key service's model). Reporting the key MediaLive uses is such a service doing
/// exactly that, and the association KMS makes on the first ask is what every
/// later ask — by this service or by the caller — resolves to, in that Region.
///
/// `None` where KMS answers no key: no KMS mounted to ask, a Region that is not a
/// Region label, or any answer that is not a key (a refusal, a fault, an answer
/// carrying no ARN). There is then no key to name, and no identifier is invented
/// for one.
pub async fn managed_kms_key_arn(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
) -> Option<String> {
    let kms = ::service_common::kms_key::kms_client(ctx, region)?;
    match kms.describe_key().key_id(MANAGED_KEY_ALIAS).send().await {
        Ok(answer) => answer.key_metadata.and_then(|key| key.arn),
        Err(error) => {
            // Visible to an operator: without this line an emulator whose KMS
            // refused the call would be indistinguishable from an account that
            // has no managed key at all.
            ::tracing::warn!(
                alias = MANAGED_KEY_ALIAS,
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "KMS named no managed key for this service, so the account configuration reports none"
            );
            None
        }
    }
}

/// The resource prefixes of the KMS ARNs that name a key: the key itself, and an
/// alias for one.
///
/// `arn:<partition>:kms:<region>:<account>:key/<key-id>` is a key's own ARN and
/// `arn:<partition>:kms:<region>:<account>:alias/<name>` is the ARN of an alias
/// that resolves to one; every other KMS ARN (a grant, say) names something that
/// is not a key.
const KMS_KEY_RESOURCE_PREFIXES: [&str; 2] = ["key/", "alias/"];

/// Whether `kms_key_id` is the ARN of a KMS key, which is what
/// `AccountConfiguration$KmsKeyId` is documented to carry: "Specify the ARN of a
/// KMS key that you have created" (`smithy_query(query="doc",
/// shape="AccountConfiguration", member="KmsKeyId")`).
///
/// The SHAPE is all that is checked — an ARN in the form every AWS ARN takes
/// ([`super::is_resource_arn`], one definition of that form for the whole
/// service), naming the KMS service, whose resource names a key. Whether the key
/// exists and whether this account may use it are not: the key is the caller's
/// own and may live in an account, a Region or a key store this emulator does not
/// keep, so a key that is syntactically a key is taken at its word rather than
/// refused for a reason the emulator cannot establish.
pub fn is_kms_key_arn(kms_key_id: &str) -> bool {
    if !super::is_resource_arn(kms_key_id) {
        return false;
    }
    // `is_resource_arn` has already established the six segments `arn`,
    // partition, service, region, account and resource. `splitn` rather than
    // `split` so a resource carrying colons of its own stays whole: the service
    // is the segment two along, and the resource is the one two along from
    // there.
    let mut segments = kms_key_id.splitn(6, ':');
    let service = segments.nth(2);
    let resource = segments.nth(2).unwrap_or_default();
    service == Some(KMS_SERVICE)
        && KMS_KEY_RESOURCE_PREFIXES
            .iter()
            .any(|prefix| resource.starts_with(prefix) && resource.len() > prefix.len())
}
