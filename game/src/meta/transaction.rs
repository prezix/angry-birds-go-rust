//! Atomic, idempotent purchase boundary.
//!
//! UI supplied amounts are never accepted: the SKU is resolved against the loaded 2.9.2 catalog and all prices/rewards
//! come from the definition data. A profile + RNG snapshot is restored whenever validation or persistence fails.

use super::data::Reward;
use super::profile::TransactionRecord;
use super::{Meta, MetaError};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PurchaseKind {
    StoreItem,
    PartsItem { rarity: String },
    Toolbox { toolbox: usize, multi: bool },
    TicketSpins { count: i32 },
    EnergyRefill,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PurchaseRequest {
    pub transaction_id: String,
    pub sku: String,
    pub kind: PurchaseKind,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PurchaseResult {
    pub transaction_id: String,
    pub sku: String,
    pub rewards: Vec<Reward>,
    pub replayed: bool,
}

/// External payment integrations must verify opaque provider data and return the provider's stable receipt id + SKU.
/// No implementation ships with the offline port.
pub trait ReceiptProvider {
    fn verify(
        &self,
        requested_sku: &str,
        opaque_receipt: &[u8],
    ) -> Result<(String, String), MetaError>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedReceipt {
    transaction_id: String,
    sku: String,
}

impl VerifiedReceipt {
    pub fn transaction_id(&self) -> &str {
        &self.transaction_id
    }
    pub fn sku(&self) -> &str {
        &self.sku
    }
}

impl Meta {
    /// Execute an in-game purchase and persist it as one operation.
    pub fn purchase(
        &mut self,
        request: PurchaseRequest,
        now: u64,
    ) -> Result<PurchaseResult, MetaError> {
        validate_identity(&request.transaction_id, &request.sku)?;
        if let Some(result) = self.replayed_result(&request.transaction_id, &request.sku)? {
            return Ok(result);
        }

        let profile_snapshot = self.profile.clone();
        let rng_snapshot = self.rng.clone();
        let rewards = match &request.kind {
            PurchaseKind::StoreItem => self.buy_shop_item(&request.sku, now),
            PurchaseKind::PartsItem { rarity } => {
                self.buy_parts_item(&request.sku, rarity, now).map(|_| {
                    vec![Reward {
                        kind: "Token".into(),
                        sub: request.sku.clone(),
                        quantity: 1,
                        star: 4,
                    }]
                })
            }
            PurchaseKind::Toolbox { toolbox, multi } => self
                .buy_toolbox_with_gems(*toolbox, *multi, now)
                .map(prizes_to_rewards),
            PurchaseKind::TicketSpins { count } => {
                self.buy_ticket_spins(*count, now).map(prizes_to_rewards)
            }
            PurchaseKind::EnergyRefill => {
                let missing = (self.energy_max() - self.energy_level(now)).max(0);
                if missing == 0 {
                    Err(MetaError::InvalidTransaction("energy is already full".into()))
                } else {
                    self.refill_energy_with_gems(now).map(|_| {
                        vec![Reward {
                            kind: "Currency".into(),
                            sub: "Energy".into(),
                            quantity: missing,
                            star: 4,
                        }]
                    })
                }
            }
        };
        self.finish_transaction(
            request.transaction_id,
            request.sku,
            rewards,
            profile_snapshot,
            rng_snapshot,
            now,
        )
    }

    /// Verify an IAP receipt. Passing no provider is the normal offline configuration and never grants a reward.
    pub fn verify_receipt(
        &self,
        requested_sku: &str,
        opaque_receipt: &[u8],
        provider: Option<&dyn ReceiptProvider>,
    ) -> Result<VerifiedReceipt, MetaError> {
        let provider = provider.ok_or(MetaError::PaymentUnavailable)?;
        let (transaction_id, sku) = provider.verify(requested_sku, opaque_receipt)?;
        validate_identity(&transaction_id, &sku)?;
        if sku != requested_sku {
            return Err(MetaError::ReceiptInvalid(
                "receipt SKU does not match request".into(),
            ));
        }
        Ok(VerifiedReceipt {
            transaction_id,
            sku,
        })
    }

    /// Grant the catalog-defined rewards for an already verified receipt. The receipt cannot supply an amount or reward.
    pub fn purchase_verified_receipt(
        &mut self,
        receipt: VerifiedReceipt,
        now: u64,
    ) -> Result<PurchaseResult, MetaError> {
        if let Some(result) = self.replayed_result(&receipt.transaction_id, &receipt.sku)? {
            return Ok(result);
        }
        let item = self
            .data
            .store
            .item(&receipt.sku)
            .cloned()
            .ok_or_else(|| MetaError::UnknownSku(receipt.sku.clone()))?;
        if !item.real_money || item.product_id.is_none() {
            return Err(MetaError::ReceiptInvalid("SKU is not receipt-only".into()));
        }
        let rewards = self
            .data
            .store
            .bundle(item.bundle_index)
            .ok_or_else(|| MetaError::UnknownSku(format!("bundle {}", item.bundle_index)))?
            .items
            .clone();
        if rewards.is_empty() || rewards.iter().any(|r| r.quantity <= 0) {
            return Err(MetaError::InvalidTransaction(
                "catalog bundle has invalid rewards".into(),
            ));
        }
        let profile_snapshot = self.profile.clone();
        let rng_snapshot = self.rng.clone();
        for reward in &rewards {
            self.apply_reward(reward, now);
        }
        self.finish_transaction(
            receipt.transaction_id,
            receipt.sku,
            Ok(rewards),
            profile_snapshot,
            rng_snapshot,
            now,
        )
    }

    fn replayed_result(
        &self,
        transaction_id: &str,
        sku: &str,
    ) -> Result<Option<PurchaseResult>, MetaError> {
        let Some(record) = self.profile.completed_transactions.get(transaction_id) else {
            return Ok(None);
        };
        if record.sku != sku {
            return Err(MetaError::TransactionConflict(transaction_id.into()));
        }
        Ok(Some(PurchaseResult {
            transaction_id: transaction_id.into(),
            sku: sku.into(),
            rewards: record.rewards.clone(),
            replayed: true,
        }))
    }

    fn finish_transaction(
        &mut self,
        transaction_id: String,
        sku: String,
        rewards: Result<Vec<Reward>, MetaError>,
        profile_snapshot: super::Profile,
        rng_snapshot: super::rng::Lrand48,
        now: u64,
    ) -> Result<PurchaseResult, MetaError> {
        let rewards = match rewards {
            Ok(rewards) if !rewards.is_empty() && rewards.iter().all(|r| r.quantity > 0) => rewards,
            Ok(_) => {
                self.profile = profile_snapshot;
                self.rng = rng_snapshot;
                return Err(MetaError::InvalidTransaction(
                    "purchase produced no valid rewards".into(),
                ));
            }
            Err(error) => {
                self.profile = profile_snapshot;
                self.rng = rng_snapshot;
                return Err(error);
            }
        };
        self.profile.completed_transactions.insert(
            transaction_id.clone(),
            TransactionRecord {
                sku: sku.clone(),
                rewards: rewards.clone(),
            },
        );
        if let Err(error) = self
            .profile
            .validate()
            .map_err(MetaError::InvalidTransaction)
            .and_then(|_| {
                self.save(now)
                    .map_err(|e| MetaError::SaveFailed(e.to_string()))
            })
        {
            self.profile = profile_snapshot;
            self.rng = rng_snapshot;
            return Err(error);
        }
        Ok(PurchaseResult {
            transaction_id,
            sku,
            rewards,
            replayed: false,
        })
    }
}

fn prizes_to_rewards(prizes: Vec<super::Prize>) -> Vec<Reward> {
    prizes
        .into_iter()
        .map(|p| {
            if p.coin_subst > 0 {
                Reward {
                    kind: "Currency".into(),
                    sub: "Coins".into(),
                    quantity: p.coin_subst,
                    star: 4,
                }
            } else {
                Reward {
                    quantity: p.quantity,
                    ..p.reward
                }
            }
        })
        .collect()
}

fn validate_identity(transaction_id: &str, sku: &str) -> Result<(), MetaError> {
    if transaction_id.trim().is_empty() || transaction_id.len() > 256 {
        return Err(MetaError::InvalidTransaction(
            "transaction id is empty or too long".into(),
        ));
    }
    if sku.trim().is_empty() || sku.len() > 128 {
        return Err(MetaError::InvalidTransaction(
            "SKU is empty or too long".into(),
        ));
    }
    Ok(())
}
