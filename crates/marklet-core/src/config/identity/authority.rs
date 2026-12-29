use std::collections::HashMap;
use std::fs;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine as _;
use chrono::Utc;
use ed25519_dalek::VerifyingKey;
use serde_json::Value;
use tokio::sync::{broadcast, watch, Mutex as AsyncMutex, Semaphore};

use crate::config::actors::{Actor, ActorKind};
use crate::config::gateway::{load_gateway_config, GatewayConfigFile, ResolvedGatewayToken};
use crate::registry::a2a_transport::{
    A2aTransport, ReqwestA2aTransport, TransportMethod, TransportProfile, TransportRequest,
};
use crate::store::turso::TursoStore;

use super::{
    identity_key_path, identity_meta_path, init_or_rotate_identity, is_eddsa_jwt_token,
    is_forbidden_local_subject, load_identity, load_or_init_identity, load_pki_directory,
    pki_directory_path, probe_challenge_message,
    replace_pki_directory as disk_replace_pki_directory,
    revoke_pki_entry as disk_revoke_pki_entry, sign_eddsa_jwt_with_iss,
    upsert_pki_entry as disk_upsert_pki_entry, validate_agent_id, validate_probe_nonce,
    verify_live_eddsa_jwt, verify_offline_eddsa_jwt, NodeIdentity, PkiAgentEntry,
    PkiDirectorySnapshot, PkiKeyStatus, ReplayJtiCache, DEFAULT_JWT_TTL_SECS,
    LIVE_JTI_CACHE_TTL_SECS,
};

const MAX_PKI_MISS_SEMAPHORE_PERMITS: usize = 4;
const MAX_PKI_MISS_COOLDOWN_ENTRIES: usize = 512;
const PKI_MISS_COOLDOWN_SECS: u64 = 2;
const OFFLINE_PKI_SYNC_COOLDOWN_SECS: u64 = 2;

#[cfg(unix)]
type FileMetaPair = Option<(Option<SystemTime>, u64, u64)>;
#[cfg(not(unix))]
type FileMetaPair = Option<(Option<SystemTime>, u64)>;

#[derive(Default)]
struct CachedNodeIdentity {
    key_meta: FileMetaPair,
    meta_file: FileMetaPair,
    identity: Option<NodeIdentity>,
}

#[derive(Default)]
struct PkiMissCooldownState {
    entries: HashMap<String, Instant>,
    last_sweep: Option<Instant>,
}

#[derive(Clone)]
struct ObservedIdentity {
    effective_agent_id: Option<String>,
    public_key: String,
}

/// Proof-carrying node identity resolved from [`IdentityAuthority`] with canonical 3-tier
/// `agent_id` precedence (`--agent-id` override -> `gateway.yaml` `agent_id` -> `identity.json`).
#[derive(Clone)]
pub struct ResolvedNodeIdentity {
    effective_agent_id: String,
    node: NodeIdentity,
    identity_epoch: u64,
}

impl std::fmt::Debug for ResolvedNodeIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedNodeIdentity")
            .field("effective_agent_id", &self.effective_agent_id)
            .field("persisted_agent_id", &self.node.agent_id())
            .field("public_key", &self.node.public_key_b64())
            .field("identity_epoch", &self.identity_epoch)
            .finish()
    }
}

impl ResolvedNodeIdentity {
    /// Canonical runtime `agent_id` (`--agent-id` -> `gateway.yaml` -> `identity.json`).
    pub fn agent_id(&self) -> &str {
        &self.effective_agent_id
    }

    /// Persisted `agent_id` recorded in `<marklet_home>/identity/identity.json`.
    pub fn persisted_agent_id(&self) -> &str {
        self.node.agent_id()
    }

    pub fn public_key_b64(&self) -> &str {
        self.node.public_key_b64()
    }

    pub fn public_key_bytes(&self) -> [u8; 32] {
        self.node.public_key_bytes()
    }

    pub fn verifying_key(&self) -> VerifyingKey {
        self.node.verifying_key()
    }

    pub fn fingerprint(&self) -> String {
        self.node.fingerprint()
    }

    pub fn created_at(&self) -> &str {
        self.node.created_at()
    }

    pub fn identity_epoch(&self) -> u64 {
        self.identity_epoch
    }

    pub fn node_identity(&self) -> &NodeIdentity {
        &self.node
    }

    /// Signs a standard 30-second request-bound `EdDSA` JWT with `iss` set to `self.agent_id()`.
    pub fn sign_request_jwt(&self, aud: &str, body_bytes: &[u8]) -> Result<String, String> {
        sign_eddsa_jwt_with_iss(
            &self.node,
            &self.effective_agent_id,
            aud,
            body_bytes,
            Utc::now().timestamp(),
            DEFAULT_JWT_TTL_SECS,
            None,
        )
    }

    /// Signs `"marklet-a2a-probe:v1:{agent_id}:{nonce}"` using `self.agent_id()` and returns
    /// `(effective_agent_id, signature_b64)`.
    pub fn sign_lan_probe(&self, nonce: &str) -> Result<(String, String), String> {
        validate_probe_nonce(nonce)?;
        let msg = probe_challenge_message(&self.effective_agent_id, nonce);
        let sig = self.node.sign_bytes(msg.as_bytes());
        Ok((self.effective_agent_id.clone(), STANDARD.encode(sig)))
    }
}

/// Sealed proof token representing an authenticated non-`local` external caller.
///
/// The wrapped [`Actor`] field is private so `local` / `user:local` / `system:local` can never
/// cross gateway or Relay pickup seams after authentication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedExternalActor {
    actor: Actor,
}

impl Deref for VerifiedExternalActor {
    type Target = Actor;

    fn deref(&self) -> &Self::Target {
        &self.actor
    }
}

impl VerifiedExternalActor {
    fn validate_non_local(actor: &Actor) -> Result<(), String> {
        if actor.is_local()
            || is_forbidden_local_subject(&actor.id)
            || actor.id.trim().is_empty()
        {
            return Err("forbidden: local actor rejected".to_string());
        }
        Ok(())
    }

    pub(crate) fn mint_system_issuer(iss: String) -> Result<Self, String> {
        let cleaned = validate_agent_id(&iss)?;
        let actor = Actor {
            kind: ActorKind::System,
            id: cleaned,
            display_name: None,
            groups: Vec::new(),
        };
        Self::validate_non_local(&actor)?;
        Ok(Self { actor })
    }

    /// Validates an actor authenticated upstream by the trusted Relay WebSocket bridge.
    pub fn from_relay_preverified(actor: Actor) -> Result<Self, String> {
        Self::validate_non_local(&actor)?;
        Ok(Self { actor })
    }

    /// Matches a presented static bearer secret against `tokens` using constant-time comparison
    /// across all non-`local` entries.
    pub fn from_static_bearer(
        presented: &str,
        tokens: &[ResolvedGatewayToken],
    ) -> Option<Self> {
        if presented.trim().is_empty() {
            return None;
        }
        let mut matched_idx: Option<usize> = None;
        for (idx, entry) in tokens.iter().enumerate() {
            if Self::validate_non_local(&entry.actor).is_err() {
                continue;
            }
            if constant_time_eq(presented.as_bytes(), entry.secret.as_bytes())
                && matched_idx.is_none()
            {
                matched_idx = Some(idx);
            }
        }
        let idx = matched_idx?;
        let actor = tokens.get(idx)?.actor.clone();
        Self::from_relay_preverified(actor).ok()
    }

    pub fn actor(&self) -> &Actor {
        &self.actor
    }

    pub fn into_actor(self) -> Actor {
        self.actor
    }
}

/// Outcome of verifying an offline queued A2A task envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfflineAuthOutcome {
    /// Fresh non-duplicate task authenticated for `caller`.
    Verified(VerifiedExternalActor),
    /// Durable replay detected in `a2a_processed_jtis` for verified `caller`.
    DuplicateJti { caller: VerifiedExternalActor },
}

/// Read-only snapshot of live identity authority state published via `watch::Sender`.
#[derive(Debug, Clone)]
pub struct AuthoritySnapshot {
    pub identity_epoch: u64,
    pub cli_agent_id_override: Option<String>,
    pub self_egress_hash: Option<String>,
    pub hub_connected: bool,
    pub pki: Arc<PkiDirectorySnapshot>,
}

/// Domain events broadcast when trust or identity state changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdentityEvent {
    PeerRevoked {
        agent_id: String,
        revoked_at_ms: i64,
    },
    IdentityRotated {
        effective_agent_id: String,
        public_key: String,
        identity_epoch: u64,
    },
    AgentIdOverrideChanged {
        cli_agent_id_override: Option<String>,
        identity_epoch: u64,
    },
}

/// Process-wide authority owning Ed25519 node identity resolution, PKI directory state,
/// Hub PKI refresh/cooldown, JWT replay protection, and Epoch-bound cache invalidation.
pub struct IdentityAuthority {
    marklet_home: PathBuf,
    transport: Arc<dyn A2aTransport>,
    write_lock: AsyncMutex<()>,
    identity_cache: Mutex<CachedNodeIdentity>,
    last_observed: Mutex<Option<ObservedIdentity>>,
    pki_file_meta: Mutex<FileMetaPair>,
    pki_miss_cooldown: Mutex<PkiMissCooldownState>,
    pki_miss_semaphore: Semaphore,
    offline_pki_sync_lock: AsyncMutex<()>,
    offline_pki_last_sync: Mutex<Option<Instant>>,
    jti_replay_cache: ReplayJtiCache,
    watch_tx: watch::Sender<AuthoritySnapshot>,
    events_tx: broadcast::Sender<IdentityEvent>,
}

impl std::fmt::Debug for IdentityAuthority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let snap = self.snapshot();
        f.debug_struct("IdentityAuthority")
            .field("marklet_home", &self.marklet_home)
            .field("identity_epoch", &snap.identity_epoch)
            .field("cli_agent_id_override", &snap.cli_agent_id_override)
            .field("hub_connected", &snap.hub_connected)
            .field("pki_agents", &snap.pki.agents.len())
            .finish()
    }
}

impl IdentityAuthority {
    /// Opens an [`IdentityAuthority`] backed by the production `ReqwestA2aTransport`.
    pub fn open(marklet_home: impl Into<PathBuf>) -> Arc<Self> {
        Self::with_transport(marklet_home, Arc::new(ReqwestA2aTransport::new()))
    }

    /// Opens an [`IdentityAuthority`] backed by a custom [`A2aTransport`] adapter.
    pub fn with_transport(
        marklet_home: impl Into<PathBuf>,
        transport: Arc<dyn A2aTransport>,
    ) -> Arc<Self> {
        let marklet_home = marklet_home.into();
        let pki_path = pki_directory_path(&marklet_home);
        let initial_pki = Arc::new(load_pki_directory(&marklet_home).unwrap_or_default());
        let initial_meta = file_meta_pair(&pki_path);
        let initial_snap = AuthoritySnapshot {
            identity_epoch: 1,
            cli_agent_id_override: None,
            self_egress_hash: None,
            hub_connected: false,
            pki: initial_pki,
        };
        let (watch_tx, _) = watch::channel(initial_snap);
        let (events_tx, _) = broadcast::channel(128);
        Arc::new(Self {
            marklet_home,
            transport,
            write_lock: AsyncMutex::new(()),
            identity_cache: Mutex::new(CachedNodeIdentity::default()),
            last_observed: Mutex::new(None),
            pki_file_meta: Mutex::new(initial_meta),
            pki_miss_cooldown: Mutex::new(PkiMissCooldownState::default()),
            pki_miss_semaphore: Semaphore::new(MAX_PKI_MISS_SEMAPHORE_PERMITS),
            offline_pki_sync_lock: AsyncMutex::new(()),
            offline_pki_last_sync: Mutex::new(None),
            jti_replay_cache: ReplayJtiCache::new(),
            watch_tx,
            events_tx,
        })
    }

    pub fn marklet_home(&self) -> &Path {
        &self.marklet_home
    }

    pub fn transport(&self) -> &Arc<dyn A2aTransport> {
        &self.transport
    }

    pub fn snapshot(&self) -> AuthoritySnapshot {
        self.watch_tx.borrow().clone()
    }

    pub fn subscribe_watch(&self) -> watch::Receiver<AuthoritySnapshot> {
        self.watch_tx.subscribe()
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<IdentityEvent> {
        self.events_tx.subscribe()
    }

    pub fn replay_cache(&self) -> &ReplayJtiCache {
        &self.jti_replay_cache
    }

    /// Sets or clears the runtime `--agent-id` override and bumps `identity_epoch` on change.
    pub fn set_cli_agent_id_override(&self, agent_id: Option<String>) -> Result<(), String> {
        let cleaned = match agent_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => Some(validate_agent_id(id)?),
            None => None,
        };
        let mut emitted: Option<IdentityEvent> = None;
        {
            let mut obs = self.last_observed.lock().unwrap();
            self.watch_tx.send_if_modified(|snap| {
                if snap.cli_agent_id_override == cleaned {
                    return false;
                }
                snap.cli_agent_id_override = cleaned.clone();
                snap.identity_epoch = snap.identity_epoch.saturating_add(1);
                if let Some(ref mut prev) = *obs {
                    prev.effective_agent_id = cleaned.clone();
                }
                emitted = Some(IdentityEvent::AgentIdOverrideChanged {
                    cli_agent_id_override: cleaned.clone(),
                    identity_epoch: snap.identity_epoch,
                });
                true
            });
        }
        if let Some(ev) = emitted {
            let _ = self.events_tx.send(ev);
        }
        Ok(())
    }

    /// Updates the caller's Hub-observed egress hash.
    pub fn set_self_egress_hash(&self, egress_hash: Option<String>) {
        let cleaned = egress_hash
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        self.watch_tx.send_if_modified(|snap| {
            if snap.self_egress_hash == cleaned {
                return false;
            }
            snap.self_egress_hash = cleaned;
            true
        });
    }

    /// Updates whether the Hub Relay WebSocket session is currently active.
    pub fn set_hub_connected(&self, connected: bool) {
        self.watch_tx.send_if_modified(|snap| {
            if snap.hub_connected == connected {
                return false;
            }
            snap.hub_connected = connected;
            true
        });
    }

    /// Resolves an already-initialized node identity without auto-generating keys on disk.
    pub async fn resolve_existing_identity(
        &self,
        gateway_cfg: Option<&GatewayConfigFile>,
    ) -> Result<Option<ResolvedNodeIdentity>, String> {
        let node_opt = self.load_cached_existing_node()?;
        let Some(node) = node_opt else {
            return Ok(None);
        };
        let owned_cfg;
        let cfg_ref = match gateway_cfg {
            Some(c) => c,
            None => {
                owned_cfg = load_gateway_config(&self.marklet_home)
                    .map(|(c, _)| c)
                    .unwrap_or_default();
                &owned_cfg
            }
        };
        let pk_b64 = node.public_key_b64().to_string();
        let mut eff_result: Result<String, String> = Ok(String::new());
        let mut epoch_out = 0u64;
        let mut emitted: Option<IdentityEvent> = None;
        {
            let mut obs = self.last_observed.lock().unwrap();
            self.watch_tx.send_if_modified(|snap| {
                let eff = match resolve_effective_agent_id(
                    snap.cli_agent_id_override.as_deref(),
                    cfg_ref,
                    &node,
                ) {
                    Ok(id) => id,
                    Err(e) => {
                        eff_result = Err(e);
                        epoch_out = snap.identity_epoch;
                        return false;
                    }
                };
                eff_result = Ok(eff.clone());
                match *obs {
                    None => {
                        *obs = Some(ObservedIdentity {
                            effective_agent_id: Some(eff),
                            public_key: pk_b64.clone(),
                        });
                        epoch_out = snap.identity_epoch;
                        false
                    }
                    Some(ref mut prev) => {
                        let pk_changed = prev.public_key != pk_b64;
                        let id_changed = prev
                            .effective_agent_id
                            .as_ref()
                            .is_some_and(|prev_id| prev_id != &eff);
                        prev.effective_agent_id = Some(eff.clone());
                        prev.public_key = pk_b64.clone();
                        if pk_changed || id_changed {
                            snap.identity_epoch = snap.identity_epoch.saturating_add(1);
                            epoch_out = snap.identity_epoch;
                            emitted = Some(IdentityEvent::IdentityRotated {
                                effective_agent_id: eff,
                                public_key: pk_b64.clone(),
                                identity_epoch: epoch_out,
                            });
                            true
                        } else {
                            epoch_out = snap.identity_epoch;
                            false
                        }
                    }
                }
            });
        }
        if let Some(ev) = emitted {
            let _ = self.events_tx.send(ev);
        }
        let effective_agent_id = eff_result?;
        Ok(Some(ResolvedNodeIdentity {
            effective_agent_id,
            node,
            identity_epoch: epoch_out,
        }))
    }

    /// Resolves the node identity (initializing `<marklet_home>/identity/` on first use).
    pub async fn resolve_identity(
        &self,
        gateway_cfg: Option<&GatewayConfigFile>,
    ) -> Result<ResolvedNodeIdentity, String> {
        if let Some(existing) = self.resolve_existing_identity(gateway_cfg).await? {
            return Ok(existing);
        }
        let _guard = self.write_lock.lock().await;
        if let Some(existing) = self.resolve_existing_identity(gateway_cfg).await? {
            return Ok(existing);
        }

        let owned_cfg;
        let cfg_ref = match gateway_cfg {
            Some(c) => c,
            None => {
                owned_cfg = load_gateway_config(&self.marklet_home)
                    .map(|(c, _)| c)
                    .unwrap_or_default();
                &owned_cfg
            }
        };
        let preferred = {
            let snap = self.snapshot();
            snap.cli_agent_id_override.clone().or_else(|| {
                cfg_ref
                    .agent_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
            })
        };
        let node = load_or_init_identity(&self.marklet_home, preferred.as_deref())?;
        self.record_cached_node(&node);
        let (effective_agent_id, epoch_out) = {
            let mut obs = self.last_observed.lock().unwrap();
            let snap = self.watch_tx.borrow();
            let eff = resolve_effective_agent_id(
                snap.cli_agent_id_override.as_deref(),
                cfg_ref,
                &node,
            )?;
            *obs = Some(ObservedIdentity {
                effective_agent_id: Some(eff.clone()),
                public_key: node.public_key_b64().to_string(),
            });
            (eff, snap.identity_epoch)
        };
        Ok(ResolvedNodeIdentity {
            effective_agent_id,
            node,
            identity_epoch: epoch_out,
        })
    }

    /// Initializes or rotates the local Ed25519 keypair, bumps `identity_epoch`, and broadcasts
    /// [`IdentityEvent::IdentityRotated`].
    pub async fn rotate_identity(
        &self,
        preferred_agent_id: Option<&str>,
        force: bool,
    ) -> Result<ResolvedNodeIdentity, String> {
        let _guard = self.write_lock.lock().await;
        let node = init_or_rotate_identity(&self.marklet_home, preferred_agent_id, force)?;
        self.record_cached_node(&node);

        let cfg = load_gateway_config(&self.marklet_home)
            .map(|(c, _)| c)
            .unwrap_or_default();
        let pk_b64 = node.public_key_b64().to_string();
        let mut eff_result: Result<String, String> = Ok(String::new());
        let mut next_epoch = 0;
        let mut rotated = false;
        {
            let mut obs = self.last_observed.lock().unwrap();
            self.watch_tx.send_if_modified(|snap| {
                let eff = match resolve_effective_agent_id(
                    snap.cli_agent_id_override.as_deref(),
                    &cfg,
                    &node,
                ) {
                    Ok(id) => id,
                    Err(e) => {
                        eff_result = Err(e);
                        return false;
                    }
                };
                eff_result = Ok(eff.clone());
                snap.identity_epoch = snap.identity_epoch.saturating_add(1);
                next_epoch = snap.identity_epoch;
                *obs = Some(ObservedIdentity {
                    effective_agent_id: Some(eff),
                    public_key: pk_b64.clone(),
                });
                rotated = true;
                true
            });
        }
        let effective_agent_id = eff_result?;

        if rotated {
            let _ = self.events_tx.send(IdentityEvent::IdentityRotated {
                effective_agent_id: effective_agent_id.clone(),
                public_key: pk_b64,
                identity_epoch: next_epoch,
            });
        }

        Ok(ResolvedNodeIdentity {
            effective_agent_id,
            node,
            identity_epoch: next_epoch,
        })
    }

    pub async fn sign_request_jwt(
        &self,
        gateway_cfg: Option<&GatewayConfigFile>,
        aud: &str,
        body_bytes: &[u8],
    ) -> Result<String, String> {
        self.resolve_identity(gateway_cfg)
            .await?
            .sign_request_jwt(aud, body_bytes)
    }

    pub async fn sign_lan_probe(
        &self,
        gateway_cfg: Option<&GatewayConfigFile>,
        nonce: &str,
    ) -> Result<(String, String), String> {
        self.resolve_identity(gateway_cfg)
            .await?
            .sign_lan_probe(nonce)
    }

    /// Returns the cached PKI directory snapshot, reloading if `<marklet_home>/cache/pki_directory.json` changed on disk.
    pub async fn pki_directory(&self) -> Arc<PkiDirectorySnapshot> {
        let path = pki_directory_path(&self.marklet_home);
        let cur_meta = file_meta_pair(&path);
        {
            let recorded = self.pki_file_meta.lock().unwrap();
            if *recorded == cur_meta {
                return self.watch_tx.borrow().pki.clone();
            }
        }
        let _guard = self.write_lock.lock().await;
        let cur_meta = file_meta_pair(&path);
        {
            let recorded = self.pki_file_meta.lock().unwrap();
            if *recorded == cur_meta {
                return self.watch_tx.borrow().pki.clone();
            }
        }
        let snapshot = Arc::new(load_pki_directory(&self.marklet_home).unwrap_or_default());
        let next_meta = file_meta_pair(&path);
        self.watch_tx.send_modify(|snap| {
            snap.pki = snapshot.clone();
        });
        *self.pki_file_meta.lock().unwrap() = next_meta;
        snapshot
    }

    pub async fn upsert_pki_entry(
        &self,
        entry: PkiAgentEntry,
    ) -> Result<Arc<PkiDirectorySnapshot>, String> {
        let _guard = self.write_lock.lock().await;
        let prev = self.watch_tx.borrow().pki.clone();
        let updated = Arc::new(disk_upsert_pki_entry(&self.marklet_home, entry.clone())?);
        let next_meta = file_meta_pair(&pki_directory_path(&self.marklet_home));
        self.watch_tx.send_modify(|snap| {
            snap.pki = updated.clone();
        });
        *self.pki_file_meta.lock().unwrap() = next_meta;

        if let Some(new_entry) = updated.agents.get(&entry.agent_id) {
            if new_entry.status == PkiKeyStatus::Revoked
                && prev
                    .agents
                    .get(&entry.agent_id)
                    .is_none_or(|old| old.status != PkiKeyStatus::Revoked)
            {
                let _ = self.events_tx.send(IdentityEvent::PeerRevoked {
                    agent_id: entry.agent_id,
                    revoked_at_ms: new_entry
                        .revoked_at
                        .unwrap_or_else(|| Utc::now().timestamp_millis()),
                });
            }
        }
        Ok(updated)
    }

    pub async fn revoke_pki_entry(
        &self,
        agent_id: &str,
        revoked_at_ms: Option<i64>,
    ) -> Result<Arc<PkiDirectorySnapshot>, String> {
        let _guard = self.write_lock.lock().await;
        let updated = Arc::new(disk_revoke_pki_entry(
            &self.marklet_home,
            agent_id,
            revoked_at_ms,
        )?);
        let next_meta = file_meta_pair(&pki_directory_path(&self.marklet_home));
        self.watch_tx.send_modify(|snap| {
            snap.pki = updated.clone();
        });
        *self.pki_file_meta.lock().unwrap() = next_meta;

        let ts = updated
            .agents
            .get(agent_id)
            .and_then(|e| e.revoked_at)
            .or(revoked_at_ms)
            .unwrap_or_else(|| Utc::now().timestamp_millis());
        let _ = self.events_tx.send(IdentityEvent::PeerRevoked {
            agent_id: agent_id.to_string(),
            revoked_at_ms: ts,
        });
        Ok(updated)
    }

    pub async fn replace_pki_directory(
        &self,
        entries: Vec<PkiAgentEntry>,
        fetched_at: Option<String>,
    ) -> Result<Arc<PkiDirectorySnapshot>, String> {
        let _guard = self.write_lock.lock().await;
        let prev = self.watch_tx.borrow().pki.clone();
        let updated = Arc::new(disk_replace_pki_directory(
            &self.marklet_home,
            entries,
            fetched_at,
        )?);
        let next_meta = file_meta_pair(&pki_directory_path(&self.marklet_home));
        self.watch_tx.send_modify(|snap| {
            snap.pki = updated.clone();
        });
        *self.pki_file_meta.lock().unwrap() = next_meta;

        for (agent_id, entry) in &updated.agents {
            if entry.status == PkiKeyStatus::Revoked
                && prev
                    .agents
                    .get(agent_id)
                    .is_none_or(|old| old.status != PkiKeyStatus::Revoked)
            {
                let _ = self.events_tx.send(IdentityEvent::PeerRevoked {
                    agent_id: agent_id.clone(),
                    revoked_at_ms: entry
                        .revoked_at
                        .unwrap_or_else(|| Utc::now().timestamp_millis()),
                });
            }
        }
        Ok(updated)
    }

    /// Fetches the full PKI directory from Hub `GET /agents` and persists it locally.
    pub async fn sync_pki_from_hub(
        &self,
        hub_url: &str,
        fallback_bearer: Option<&str>,
    ) -> Result<Arc<PkiDirectorySnapshot>, String> {
        let base = hub_url.trim().trim_end_matches('/');
        if base.is_empty() {
            return Err("empty hub_url".to_string());
        }
        let jwt = self.sign_request_jwt(None, "hub", b"").await?;
        let url = format!("{base}/agents");

        let mut resp = self
            .transport
            .exchange(TransportRequest {
                profile: TransportProfile::Hub,
                method: TransportMethod::Get,
                url: url.clone(),
                headers: vec![("authorization".to_string(), format!("Bearer {jwt}"))],
                body: Vec::new(),
                timeout: Duration::from_secs(3),
                stream_sse: false,
            })
            .await
            .map_err(|e| format!("failed to fetch `{url}`: {e}"))?;

        if resp.status == 401 {
            if let Some(tok) = fallback_bearer.map(str::trim).filter(|s| !s.is_empty()) {
                resp = self
                    .transport
                    .exchange(TransportRequest {
                        profile: TransportProfile::Hub,
                        method: TransportMethod::Get,
                        url: url.clone(),
                        headers: vec![("authorization".to_string(), format!("Bearer {tok}"))],
                        body: Vec::new(),
                        timeout: Duration::from_secs(3),
                        stream_sse: false,
                    })
                    .await
                    .map_err(|e| format!("failed to fetch `{url}`: {e}"))?;
            }
        }

        if !resp.is_success() {
            return Err(format!("GET /agents failed with HTTP {}", resp.status));
        }

        let body_bytes = resp
            .into_bytes()
            .await
            .map_err(|e| format!("failed to read `{url}`: {e}"))?;
        let body: Value = serde_json::from_slice(&body_bytes).map_err(|e| e.to_string())?;
        let mut entries = parse_pki_entries_from_hub_agents(&body);
        if let Some(revoked_arr) = body.get("revoked_agents").and_then(|v| v.as_array()) {
            for item in revoked_arr {
                if let Some(aid) = item.get("agent_id").and_then(|v| v.as_str()) {
                    if !entries.iter().any(|e| e.agent_id == aid) {
                        entries.push(PkiAgentEntry {
                            agent_id: aid.to_string(),
                            public_key: String::new(),
                            status: PkiKeyStatus::Revoked,
                            display_name: None,
                            lan_urls: Vec::new(),
                            egress_hash: None,
                            updated_at: item.get("updated_at").and_then(|v| v.as_i64()),
                            revoked_at: item.get("updated_at").and_then(|v| v.as_i64()),
                        });
                    }
                }
            }
        }
        self.replace_pki_directory(entries, None).await
    }

    /// Refreshes a missing `iss` entry from Hub `GET /agents/{iss}` with a 2s per-issuer cooldown,
    /// falling back gracefully to the current local PKI directory if Hub is unreachable.
    pub async fn refresh_pki_from_hub_on_miss(
        &self,
        cfg: &GatewayConfigFile,
        token: &str,
    ) -> Arc<PkiDirectorySnapshot> {
        let pki = self.pki_directory().await;
        let Some(iss) = extract_unverified_jwt_iss(token) else {
            return pki;
        };
        if pki.agents.contains_key(&iss) {
            return pki;
        }
        let Some(hub_cfg) = cfg.effective_hub() else {
            return pki;
        };
        if !hub_cfg.enabled.unwrap_or(true) {
            return pki;
        }
        let Some(hub_url) = hub_cfg
            .url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return pki;
        };
        {
            let cd = self.pki_miss_cooldown.lock().unwrap();
            if let Some(last) = cd.entries.get(&iss)
                && last.elapsed() < Duration::from_secs(PKI_MISS_COOLDOWN_SECS)
            {
                return pki;
            }
        }
        let Ok(_permit) = self.pki_miss_semaphore.try_acquire() else {
            return pki;
        };
        {
            let mut cd = self.pki_miss_cooldown.lock().unwrap();
            if let Some(last) = cd.entries.get(&iss)
                && last.elapsed() < Duration::from_secs(PKI_MISS_COOLDOWN_SECS)
            {
                return pki;
            }
            if cd.entries.len() >= MAX_PKI_MISS_COOLDOWN_ENTRIES {
                if cd
                    .last_sweep
                    .is_none_or(|t| t.elapsed() >= Duration::from_secs(1))
                {
                    cd.entries
                        .retain(|_, t| t.elapsed() < Duration::from_secs(PKI_MISS_COOLDOWN_SECS));
                    cd.last_sweep = Some(Instant::now());
                }
                if !cd.entries.contains_key(&iss)
                    && cd.entries.len() >= MAX_PKI_MISS_COOLDOWN_ENTRIES
                {
                    return pki;
                }
            }
            cd.entries.insert(iss.clone(), Instant::now());
        }

        let Ok(jwt) = self.sign_request_jwt(Some(cfg), "hub", b"").await else {
            return pki;
        };
        let url = format!("{}/agents/{iss}", hub_url.trim_end_matches('/'));
        let Ok(resp) = self
            .transport
            .exchange(TransportRequest {
                profile: TransportProfile::Hub,
                method: TransportMethod::Get,
                url,
                headers: vec![("authorization".to_string(), format!("Bearer {jwt}"))],
                body: Vec::new(),
                timeout: Duration::from_millis(1_000),
                stream_sse: false,
            })
            .await
        else {
            return pki;
        };
        if !resp.is_success() {
            return pki;
        }
        let Ok(bytes) = resp.into_bytes().await else {
            return pki;
        };
        let Ok(val) = serde_json::from_slice::<Value>(&bytes) else {
            return pki;
        };
        let Some(entry) = parse_single_pki_entry(&val) else {
            return pki;
        };
        self.upsert_pki_entry(entry).await.unwrap_or(pki)
    }

    /// Dual-mode bearer authentication (`EdDSA` JWT or static bearer fallback) yielding a sealed
    /// non-`local` [`VerifiedExternalActor`].
    pub async fn verify_live_bearer(
        &self,
        presented_token: &str,
        raw_body: &[u8],
        gateway_cfg: &GatewayConfigFile,
        static_tokens: &[ResolvedGatewayToken],
        now_secs: i64,
    ) -> Result<VerifiedExternalActor, String> {
        if is_eddsa_jwt_token(presented_token) {
            let expected_aud = self
                .resolve_identity(Some(gateway_cfg))
                .await
                .map_err(|e| format!("unauthorized: local node identity unavailable ({e})"))?
                .agent_id()
                .to_string();
            let pki = self
                .refresh_pki_from_hub_on_miss(gateway_cfg, presented_token)
                .await;
            let claims = verify_live_eddsa_jwt(
                presented_token,
                &pki,
                &self.jti_replay_cache,
                &expected_aud,
                raw_body,
                now_secs,
            )?;
            return VerifiedExternalActor::mint_system_issuer(claims.iss).map_err(|_| {
                "unauthorized: forbidden `local` issuer".to_string()
            });
        }

        VerifiedExternalActor::from_static_bearer(presented_token, static_tokens)
            .ok_or_else(|| "unauthorized: invalid bearer token".to_string())
    }

    /// Stage 2 offline pickup authentication & durable `a2a_processed_jtis` replay check.
    #[allow(clippy::too_many_arguments)]
    pub async fn verify_offline_task_auth(
        &self,
        bearer_opt: Option<&str>,
        raw_body: &[u8],
        enqueued_at_secs: i64,
        offline_ttl_secs: i64,
        relay_preverified: Option<Actor>,
        gateway_cfg: &GatewayConfigFile,
        static_tokens: &[ResolvedGatewayToken],
        hub_refresh: Option<(&str, Option<&str>)>,
        store: &TursoStore,
    ) -> Result<OfflineAuthOutcome, String> {
        let Some(bearer) = bearer_opt.map(str::trim).filter(|s| !s.is_empty()) else {
            return Err("unauthorized: missing bearer credential on offline task".to_string());
        };

        if is_eddsa_jwt_token(bearer) {
            let mut pki = self.pki_directory().await;
            let iss_opt = extract_unverified_jwt_iss(bearer);
            let need_refresh = iss_opt
                .as_deref()
                .is_some_and(|iss| !pki.agents.contains_key(iss));
            if need_refresh && let Some((hub_url, fallback_bearer)) = hub_refresh {
                let _sync_guard = self.offline_pki_sync_lock.lock().await;
                pki = self.pki_directory().await;
                let still_missing = iss_opt
                    .as_deref()
                    .is_some_and(|iss| !pki.agents.contains_key(iss));
                let cooldown_ok = {
                    let last = self.offline_pki_last_sync.lock().unwrap();
                    last.is_none_or(|t| {
                        t.elapsed() >= Duration::from_secs(OFFLINE_PKI_SYNC_COOLDOWN_SECS)
                    })
                };
                if still_missing && cooldown_ok {
                    *self.offline_pki_last_sync.lock().unwrap() = Some(Instant::now());
                    if let Ok(refreshed) = self.sync_pki_from_hub(hub_url, fallback_bearer).await
                    {
                        pki = refreshed;
                    }
                }
            }

            let expected_aud = self
                .resolve_identity(Some(gateway_cfg))
                .await
                .map_err(|e| format!("unauthorized: local node identity unavailable ({e})"))?
                .agent_id()
                .to_string();
            let now_secs = Utc::now().timestamp();
            let claims = verify_offline_eddsa_jwt(
                bearer,
                &pki,
                &expected_aud,
                raw_body,
                enqueued_at_secs,
                now_secs,
                offline_ttl_secs,
            )?;
            let caller = VerifiedExternalActor::mint_system_issuer(claims.iss.clone())?;
            if let Err(err) = self.jti_replay_cache.check_and_insert(
                &claims.iss,
                &claims.jti,
                now_secs,
                LIVE_JTI_CACHE_TTL_SECS,
            ) {
                if err.starts_with("replay_detected:") {
                    return Ok(OfflineAuthOutcome::DuplicateJti { caller });
                }
                return Err(err);
            }
            let expires_at = claims
                .iat
                .saturating_add(offline_ttl_secs)
                .saturating_add(60);
            let inserted = store
                .try_record_a2a_jti(&claims.iss, &claims.jti, expires_at)
                .await?;
            return if inserted {
                Ok(OfflineAuthOutcome::Verified(caller))
            } else {
                Ok(OfflineAuthOutcome::DuplicateJti { caller })
            };
        }

        let now_secs = Utc::now().timestamp();
        if now_secs.saturating_sub(enqueued_at_secs) > offline_ttl_secs {
            return Err("unauthorized: offline task exceeded offline_task_ttl".to_string());
        }

        if let Some(actor) = relay_preverified {
            return VerifiedExternalActor::from_relay_preverified(actor)
                .map(OfflineAuthOutcome::Verified);
        }

        VerifiedExternalActor::from_static_bearer(bearer, static_tokens)
            .map(OfflineAuthOutcome::Verified)
            .ok_or_else(|| "unauthorized: invalid static bearer credential on offline task".to_string())
    }

    fn load_cached_existing_node(&self) -> Result<Option<NodeIdentity>, String> {
        let key_path = identity_key_path(&self.marklet_home);
        let meta_path = identity_meta_path(&self.marklet_home);
        let cur_key = file_meta_pair(&key_path);
        let cur_meta = file_meta_pair(&meta_path);

        {
            let guard = self.identity_cache.lock().unwrap();
            if let Some(ref cached) = guard.identity {
                if guard.key_meta == cur_key && guard.meta_file == cur_meta {
                    return Ok(Some(cached.clone()));
                }
            }
        }

        let loaded = load_identity(&self.marklet_home)?;
        let next_key = file_meta_pair(&key_path);
        let next_meta = file_meta_pair(&meta_path);
        let mut guard = self.identity_cache.lock().unwrap();
        guard.identity = loaded.clone();
        guard.key_meta = next_key;
        guard.meta_file = next_meta;
        Ok(loaded)
    }

    fn record_cached_node(&self, node: &NodeIdentity) {
        let next_key = file_meta_pair(&identity_key_path(&self.marklet_home));
        let next_meta = file_meta_pair(&identity_meta_path(&self.marklet_home));
        let mut guard = self.identity_cache.lock().unwrap();
        guard.identity = Some(node.clone());
        guard.key_meta = next_key;
        guard.meta_file = next_meta;
    }
}

fn resolve_effective_agent_id(
    cli_override: Option<&str>,
    gateway_cfg: &GatewayConfigFile,
    node: &NodeIdentity,
) -> Result<String, String> {
    let candidate = cli_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            gateway_cfg
                .agent_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| node.agent_id());
    validate_agent_id(candidate)
}

fn file_meta_pair(path: &Path) -> FileMetaPair {
    let meta = fs::metadata(path).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((meta.modified().ok(), meta.len(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        Some((meta.modified().ok(), meta.len()))
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let max_len = a.len().max(b.len());
    let mut diff = a.len() ^ b.len();
    for i in 0..max_len {
        let lhs = *a.get(i).unwrap_or(&0);
        let rhs = *b.get(i).unwrap_or(&0);
        diff |= usize::from(lhs ^ rhs);
    }
    diff == 0
}

fn extract_unverified_jwt_iss(token: &str) -> Option<String> {
    let mut parts = token.trim().split('.');
    let (_, Some(payload_b64), Some(_), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    let bytes = URL_SAFE_NO_PAD.decode(payload_b64).ok()?;
    let val: Value = serde_json::from_slice(&bytes).ok()?;
    let raw_iss = val.get("iss")?.as_str()?;
    validate_agent_id(raw_iss).ok()
}

fn parse_single_pki_entry(val: &Value) -> Option<PkiAgentEntry> {
    let agent_id = val
        .get("agent_id")
        .or_else(|| val.get("id"))
        .and_then(|v| v.as_str())?
        .to_string();
    let status = match val.get("status").and_then(|v| v.as_str()) {
        Some("revoked") => PkiKeyStatus::Revoked,
        _ => PkiKeyStatus::Active,
    };
    let public_key = val
        .get("public_key")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let lan_urls = val
        .get("lan_urls")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    Some(PkiAgentEntry {
        agent_id,
        public_key,
        status,
        display_name: val
            .get("display_name")
            .and_then(|v| v.as_str())
            .map(ToString::to_string),
        lan_urls,
        egress_hash: val
            .get("egress_hash")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(ToString::to_string),
        updated_at: val.get("updated_at").and_then(|v| v.as_i64()),
        revoked_at: val.get("revoked_at").and_then(|v| v.as_i64()),
    })
}

fn parse_pki_entries_from_hub_agents(val: &Value) -> Vec<PkiAgentEntry> {
    let Some(arr) = val.get("agents").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    arr.iter().filter_map(parse_single_pki_entry).collect()
}
