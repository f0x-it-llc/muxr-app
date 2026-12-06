//! App-scoped, not route-scoped: two paywalls must not disagree. `entitlement` is seeded from the store's cached answer;
//! the launch refresh overwrites it (so a refund propagates) and a failed one leaves it alone, so an unreachable
//! store never downgrades a paying install. `busy` is single-flight: buying and restoring share it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use clean_signals::{ControllerCore, Failure, NoParams, RunOptions};
use frust::{Get, GetUntracked, RwSignal, Set};

use crate::failure::AppFailure;
use crate::features::connect::domain::entities::SavedServer;
use crate::features::pro::di::SharedEntitlementRepository;
use crate::features::pro::domain::entities::{
    Entitlement, ProFeature, ProOffer, PurchaseOutcome, RestoreResult, ServerLimitVerdict,
};
use crate::features::pro::domain::use_cases::check_server_limit::check_new_server_limit;
use crate::features::pro::domain::use_cases::{
    FetchOffer, PurchasePro, RefreshEntitlement, RestorePurchases, check_server_limit,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestoreOutcome {
    Restored,
    Pending,
    NothingToRestore,
    Unavailable,
    Failed(String),
    Busy,
}

type EntitlementListener = Arc<dyn Fn(Entitlement) + Send + Sync>;

pub struct ProController {
    core: ControllerCore<AppFailure>,
    refresh_entitlement: RefreshEntitlement,
    fetch_offer: FetchOffer,
    purchase_pro: PurchasePro,
    restore_purchases: RestorePurchases,
    store: SharedEntitlementRepository,
    pub entitlement: RwSignal<Entitlement>,
    /// False until a refresh, purchase or restore answers; a failed refresh leaves it, so a cached `Free` stays a guess.
    pub resolved: RwSignal<bool>,
    /// `None` covers both "not asked yet" and "this platform cannot sell it".
    pub offer: RwSignal<Option<ProOffer>>,
    pub offer_settled: RwSignal<bool>,
    pub busy: RwSignal<bool>,
    pub last_outcome: RwSignal<Option<PurchaseOutcome>>,
    refreshing: AtomicBool,
    listeners: Mutex<Vec<EntitlementListener>>,
}

fn quietly() -> RunOptions<AppFailure> {
    RunOptions {
        emit_failure: false,
        ..RunOptions::default()
    }
}

fn feature_unlocked(entitlement: Entitlement, feature: ProFeature) -> bool {
    !feature.requires_pro() || entitlement.is_pro()
}

impl ProController {
    pub fn new(repository: SharedEntitlementRepository) -> Self {
        let cached = repository.cached();
        Self {
            core: ControllerCore::new(),
            refresh_entitlement: RefreshEntitlement::new(Arc::clone(&repository)),
            fetch_offer: FetchOffer::new(Arc::clone(&repository)),
            purchase_pro: PurchasePro::new(Arc::clone(&repository)),
            restore_purchases: RestorePurchases::new(Arc::clone(&repository)),
            store: repository,
            entitlement: RwSignal::new(cached),
            resolved: RwSignal::new(false),
            offer: RwSignal::new(None),
            offer_settled: RwSignal::new(false),
            busy: RwSignal::new(false),
            last_outcome: RwSignal::new(None),
            refreshing: AtomicBool::new(false),
            listeners: Mutex::new(Vec::new()),
        }
    }

    pub fn core(&self) -> &ControllerCore<AppFailure> {
        &self.core
    }

    /// Runs after the signal is set, and only when the entitlement actually changed.
    pub fn on_entitlement_change(&self, listener: impl Fn(Entitlement) + Send + Sync + 'static) {
        self.lock_listeners().push(Arc::new(listener));
    }

    fn lock_listeners(&self) -> std::sync::MutexGuard<'_, Vec<EntitlementListener>> {
        self.listeners
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn publish(&self, entitlement: Entitlement) {
        let changed = self.entitlement.get_untracked() != entitlement;
        self.entitlement.set(entitlement);
        if changed {
            let listeners = self.lock_listeners().clone();
            for listener in listeners {
                listener(entitlement);
            }
        }
    }

    /// Never user-initiated, so a failure is logged, not announced.
    pub async fn refresh(&self) {
        self.refreshing.store(true, Ordering::SeqCst);
        let answer = self
            .core
            .run(&self.refresh_entitlement, NoParams, quietly())
            .await;
        self.refreshing.store(false, Ordering::SeqCst);
        match answer {
            Ok(entitlement) => {
                self.publish(entitlement);
                self.resolved.set(true);
            }
            Err(failure) => log::warn!("pro: entitlement refresh failed: {failure}"),
        }
    }

    /// Asks the store again while the entitlement is still a guess; a refresh already in flight is left to answer.
    pub async fn resolve(&self) {
        if !self.resolved.get_untracked() && !self.refreshing.load(Ordering::SeqCst) {
            self.refresh().await;
        }
    }

    pub async fn follow_store_changes(&self) {
        loop {
            self.store.store_changed().await;
            if !self.busy.get_untracked() {
                self.refresh().await;
            }
        }
    }

    /// `None` publishes as itself, and a failed lookup settles the same way.
    pub async fn load_offer(&self) {
        self.offer_settled.set(false);
        match self.core.run(&self.fetch_offer, NoParams, quietly()).await {
            Ok(offer) => self.offer.set(offer),
            Err(failure) => log::warn!("pro: offer lookup failed: {failure}"),
        }
        self.offer_settled.set(true);
    }

    /// A buy raised while one is in flight is refused as `Cancelled` without reaching the store;
    /// a failure stays off the failure sink so one store failure is one toast.
    pub async fn purchase(&self) -> PurchaseOutcome {
        if self.busy.get_untracked() {
            return PurchaseOutcome::Cancelled;
        }
        self.busy.set(true);
        let outcome = match self.core.run(&self.purchase_pro, NoParams, quietly()).await {
            Ok(outcome) => outcome,
            Err(failure) => PurchaseOutcome::Failed(failure.user_message()),
        };
        match outcome {
            PurchaseOutcome::Purchased => {
                self.publish(Entitlement::Pro);
                self.resolved.set(true);
            }
            PurchaseOutcome::Pending => {
                self.publish(Entitlement::Pending);
                self.resolved.set(true);
            }
            _ => {}
        }
        self.last_outcome.set(Some(outcome.clone()));
        self.busy.set(false);
        outcome
    }

    /// Read off the entitlement alone, an offline restore would tell a paying user the account owns nothing.
    pub async fn restore(&self) -> RestoreOutcome {
        if self.busy.get_untracked() {
            return RestoreOutcome::Busy;
        }
        self.busy.set(true);
        let outcome = match self
            .core
            .run(&self.restore_purchases, NoParams, RunOptions::default())
            .await
        {
            Ok(RestoreResult::Found(entitlement)) => {
                self.publish(entitlement);
                self.resolved.set(true);
                match entitlement {
                    Entitlement::Pro => RestoreOutcome::Restored,
                    Entitlement::Pending => RestoreOutcome::Pending,
                    Entitlement::Free => RestoreOutcome::NothingToRestore,
                }
            }
            Ok(RestoreResult::Unavailable) => RestoreOutcome::Unavailable,
            Err(failure) => RestoreOutcome::Failed(failure.user_message()),
        };
        self.busy.set(false);
        outcome
    }

    /// Untracked: a press handler has no ambient owner on desktop for a tracked read.
    pub fn is_pro_untracked(&self) -> bool {
        self.entitlement.get_untracked().is_pro()
    }

    pub fn can_use(&self, feature: ProFeature) -> bool {
        feature_unlocked(self.entitlement.get(), feature)
    }

    /// Unusable and still unresolved reads as unknown, so a guard waits rather than deciding on a cold cache.
    pub fn is_deciding(&self, feature: ProFeature) -> bool {
        !self.can_use(feature) && !self.resolved.get()
    }

    pub fn can_use_untracked(&self, feature: ProFeature) -> bool {
        feature_unlocked(self.entitlement.get_untracked(), feature)
    }

    pub fn verdict_for(&self, saved: &[SavedServer], endpoint: &str) -> ServerLimitVerdict {
        check_server_limit(self.entitlement.get_untracked(), saved, endpoint)
    }

    pub fn new_server_verdict(&self, saved: &[SavedServer]) -> ServerLimitVerdict {
        let entitlement = self.entitlement.get_untracked();
        check_new_server_limit(entitlement, saved)
    }
}
