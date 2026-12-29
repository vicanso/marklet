use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use marklet_core::config::networks::{
    evaluate_network_profile_with_probe, load_networks_file, networks_file_path,
    parse_networks_yaml, save_networks_file, serialize_networks_yaml, validate_network_profile,
    LocalNetInterface, NetworkProfileEntry, NetworkProfileTestResult, NetworksYamlFile,
    DEFAULT_PROBE_TIMEOUT_MS, GLOBAL_NETWORKS_REL_PATH,
};
use marklet_core::engine::events::RunEvent;

use super::{AutorunEngine, AutorunError};
use crate::types::{NetworkProfileOverviewItem, NetworksOverview, ScheduleNetworkStatus};

pub const NETWORK_EVAL_CACHE_TTL: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct NetworkEvalCache {
    pub last_interfaces: Vec<LocalNetInterface>,
    pub entries: HashMap<String, (Instant, NetworkProfileEntry, NetworkProfileTestResult)>,
}

impl AutorunEngine {
    pub(crate) fn load_networks_yaml_best_effort(&self) -> NetworksYamlFile {
        load_networks_file(&self.marklet_home)
            .map(|(file, _)| file)
            .unwrap_or_default()
    }

    /// Returns configured global network profile names for static Workflow validation.
    pub fn configured_network_names(&self) -> HashSet<String> {
        self.load_networks_yaml_best_effort()
            .networks
            .into_keys()
            .collect()
    }

    pub(crate) async fn invalidate_network_cache_and_notify(&self) {
        {
            let mut cache = self.network_eval_cache.write().await;
            cache.entries.clear();
        }
        let Some(daemon) = self.daemon() else {
            return;
        };
        let ws_ids: Vec<String> = daemon.runtimes.read().await.keys().cloned().collect();
        for workspace_id in ws_ids {
            let _ = self
                .events_tx
                .send(RunEvent::WorkspaceChanged { workspace_id });
        }
    }

    /// Evaluates one network profile using the 30s monotonic cache and active-interface diff invalidation.
    /// Returns `(result, was_cache_hit)`.
    pub(crate) async fn evaluate_cached_network_profile(
        &self,
        name: &str,
        entry: &NetworkProfileEntry,
        interfaces: &[LocalNetInterface],
    ) -> (NetworkProfileTestResult, bool) {
        let now_mono = self.clock.now_mono();
        {
            let mut cache = self.network_eval_cache.write().await;
            if cache.last_interfaces.as_slice() != interfaces {
                cache.entries.clear();
                cache.last_interfaces = interfaces.to_vec();
            }
            if let Some((checked_at, cached_entry, cached_res)) = cache.entries.get(name)
                && cached_entry == entry
                && now_mono.saturating_duration_since(*checked_at) < NETWORK_EVAL_CACHE_TTL
            {
                return (cached_res.clone(), true);
            }
        }

        let result = evaluate_network_profile_with_probe(
            entry,
            interfaces,
            Duration::from_millis(DEFAULT_PROBE_TIMEOUT_MS),
            self.probe.as_ref(),
        )
        .await;

        let current_interfaces = self.probe.list_interfaces();
        if current_interfaces.as_slice() == interfaces {
            let checked_mono = self.clock.now_mono();
            let mut cache = self.network_eval_cache.write().await;
            if cache.last_interfaces.as_slice() != interfaces {
                cache.entries.clear();
                cache.last_interfaces = interfaces.to_vec();
            }
            cache
                .entries
                .insert(name.to_string(), (checked_mono, entry.clone(), result.clone()));
        }
        (result, false)
    }

    /// Evaluates a Workflow's `schedule.network` requirement list (OR across named profiles).
    /// Returns `(status, matched_network, unconfigured_networks, cache_hits, cache_misses)`.
    pub(crate) async fn evaluate_schedule_network_gate(
        &self,
        networks_file: &NetworksYamlFile,
        required: &[String],
        interfaces: &[LocalNetInterface],
    ) -> (
        Option<ScheduleNetworkStatus>,
        Option<String>,
        Vec<String>,
        usize,
        usize,
    ) {
        if required.is_empty() {
            return (None, None, Vec::new(), 0, 0);
        }

        let mut unconfigured = Vec::new();
        for net_name in required {
            if !networks_file.networks.contains_key(net_name) {
                unconfigured.push(net_name.clone());
            }
        }

        let mut hits = 0usize;
        let mut misses = 0usize;
        for net_name in required {
            let Some(entry) = networks_file.networks.get(net_name) else {
                continue;
            };
            let (res, hit) = self
                .evaluate_cached_network_profile(net_name, entry, interfaces)
                .await;
            if hit {
                hits += 1;
            } else {
                misses += 1;
            }
            if res.matched {
                return (
                    Some(ScheduleNetworkStatus::Matched),
                    Some(net_name.clone()),
                    unconfigured,
                    hits,
                    misses,
                );
            }
        }

        if !unconfigured.is_empty() {
            (
                Some(ScheduleNetworkStatus::Unconfigured),
                None,
                unconfigured,
                hits,
                misses,
            )
        } else {
            (
                Some(ScheduleNetworkStatus::Waiting),
                None,
                Vec::new(),
                hits,
                misses,
            )
        }
    }

    async fn collect_network_references(&self) -> BTreeMap<String, Vec<String>> {
        let mut refs: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let Ok(workspaces) = self.store.list_workspaces().await else {
            return refs;
        };
        for ws in workspaces {
            let wf_dir = Path::new(&ws.path).join("workflows");
            if !wf_dir.exists() {
                continue;
            }
            let cached = self.workflow_cache.load(&wf_dir);
            for parsed in &cached.workflows {
                let Some(sched) = &parsed.schedule else {
                    continue;
                };
                for net_name in &sched.network {
                    refs.entry(net_name.clone())
                        .or_default()
                        .push(format!("{} / {}", ws.name, parsed.name));
                }
            }
        }
        for list in refs.values_mut() {
            list.sort();
            list.dedup();
        }
        refs
    }

    async fn build_networks_overview(
        &self,
        file: NetworksYamlFile,
        raw_yaml: String,
    ) -> NetworksOverview {
        let path = networks_file_path(&self.marklet_home)
            .display()
            .to_string();
        let interfaces = self.probe.list_interfaces();
        let refs = self.collect_network_references().await;

        let mut items = Vec::with_capacity(file.networks.len());
        for (name, entry) in file.networks {
            let (status, _) = self
                .evaluate_cached_network_profile(&name, &entry, &interfaces)
                .await;
            let referenced_by = refs.get(&name).cloned().unwrap_or_default();
            items.push(NetworkProfileOverviewItem {
                name,
                label: entry.label,
                cidrs: entry.cidrs,
                probes: entry.probes,
                exclude_vpn: entry.exclude_vpn,
                referenced_by,
                status,
            });
        }

        NetworksOverview {
            path,
            raw_yaml,
            interfaces,
            networks: items,
        }
    }

    /// Returns configured global network profiles, active interfaces, and cached match states.
    pub async fn networks_overview(&self) -> Result<NetworksOverview, AutorunError> {
        let (file, raw_yaml) = {
            let _guard = self.networks_lock.lock().await;
            let path = networks_file_path(&self.marklet_home);
            let raw = match std::fs::read_to_string(&path) {
                Ok(content) => content,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(err) => {
                    return Err(AutorunError::InvalidConfig(format!(
                        "failed to read networks config `{}`: {err}",
                        path.display()
                    )));
                }
            };
            let parsed = if raw.trim().is_empty() {
                NetworksYamlFile::default()
            } else {
                parse_networks_yaml(&raw, GLOBAL_NETWORKS_REL_PATH)
                    .map_err(AutorunError::InvalidConfig)?
            };
            let effective_raw = if raw.trim().is_empty() {
                serialize_networks_yaml(&parsed).map_err(AutorunError::InvalidConfig)?
            } else {
                raw
            };
            (parsed, effective_raw)
        };
        Ok(self.build_networks_overview(file, raw_yaml).await)
    }

    /// Validates and saves raw `<marklet_home>/config/networks.yaml`.
    pub async fn save_networks_yaml(&self, raw_yaml: &str) -> Result<NetworksOverview, AutorunError> {
        let parsed =
            parse_networks_yaml(raw_yaml, GLOBAL_NETWORKS_REL_PATH).map_err(AutorunError::InvalidConfig)?;
        let saved = {
            let _guard = self.networks_lock.lock().await;
            let (saved, _) =
                save_networks_file(&self.marklet_home, &parsed).map_err(AutorunError::InvalidConfig)?;
            saved
        };
        self.invalidate_network_cache_and_notify().await;
        let canonical_yaml =
            serialize_networks_yaml(&saved).map_err(AutorunError::InvalidConfig)?;
        Ok(self.build_networks_overview(saved, canonical_yaml).await)
    }

    /// Inserts or updates a named network profile inside `<marklet_home>/config/networks.yaml`.
    pub async fn upsert_network_profile(
        &self,
        previous_name: Option<&str>,
        name: &str,
        entry: NetworkProfileEntry,
    ) -> Result<NetworksOverview, AutorunError> {
        let trimmed_name = name.trim().to_string();
        let clean_entry =
            validate_network_profile(&trimmed_name, &entry).map_err(AutorunError::InvalidConfig)?;
        let prev_trimmed = previous_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        let saved = {
            let _guard = self.networks_lock.lock().await;
            let (mut file, _) =
                load_networks_file(&self.marklet_home).map_err(AutorunError::InvalidConfig)?;
            let renaming = prev_trimmed.as_deref() != Some(trimmed_name.as_str());
            if prev_trimmed.is_none() && file.networks.contains_key(&trimmed_name) {
                return Err(AutorunError::InvalidConfig(format!(
                    "network profile `{trimmed_name}` already exists"
                )));
            }
            if let Some(prev) = &prev_trimmed
                && renaming
            {
                if file.networks.contains_key(&trimmed_name) {
                    return Err(AutorunError::InvalidConfig(format!(
                        "cannot rename `{prev}` to `{trimmed_name}`: profile already exists"
                    )));
                }
                file.networks.remove(prev);
            }
            file.networks.insert(trimmed_name, clean_entry);
            let (saved, _) =
                save_networks_file(&self.marklet_home, &file).map_err(AutorunError::InvalidConfig)?;
            saved
        };

        self.invalidate_network_cache_and_notify().await;
        let canonical_yaml =
            serialize_networks_yaml(&saved).map_err(AutorunError::InvalidConfig)?;
        Ok(self.build_networks_overview(saved, canonical_yaml).await)
    }

    /// Deletes a named network profile from `<marklet_home>/config/networks.yaml`.
    pub async fn delete_network_profile(&self, name: &str) -> Result<NetworksOverview, AutorunError> {
        let trimmed = name.trim();
        let saved = {
            let _guard = self.networks_lock.lock().await;
            let (mut file, _) =
                load_networks_file(&self.marklet_home).map_err(AutorunError::InvalidConfig)?;
            if file.networks.remove(trimmed).is_none() {
                return Err(AutorunError::InvalidConfig(format!(
                    "network profile `{trimmed}` not found"
                )));
            }
            let (saved, _) =
                save_networks_file(&self.marklet_home, &file).map_err(AutorunError::InvalidConfig)?;
            saved
        };

        self.invalidate_network_cache_and_notify().await;
        let canonical_yaml =
            serialize_networks_yaml(&saved).map_err(AutorunError::InvalidConfig)?;
        Ok(self.build_networks_overview(saved, canonical_yaml).await)
    }

    /// Runs an uncached live evaluation against either a saved profile name or a draft profile.
    pub async fn test_network_profile(
        &self,
        name: Option<&str>,
        profile: Option<NetworkProfileEntry>,
    ) -> Result<NetworkProfileTestResult, AutorunError> {
        let trimmed_name = name.map(str::trim).filter(|s| !s.is_empty());
        let (target_name, target_entry, cache_as_saved) = match profile {
            Some(draft) => {
                let validation_name = trimmed_name.unwrap_or("draft");
                let clean = validate_network_profile(validation_name, &draft)
                    .map_err(AutorunError::InvalidConfig)?;
                (trimmed_name.map(ToString::to_string), clean, false)
            }
            None => {
                let key = trimmed_name.ok_or_else(|| {
                    AutorunError::InvalidConfig(
                        "either `name` or `profile` must be supplied".to_string(),
                    )
                })?;
                let file = {
                    let _guard = self.networks_lock.lock().await;
                    load_networks_file(&self.marklet_home)
                        .map_err(AutorunError::InvalidConfig)?
                        .0
                };
                let entry = file.networks.get(key).cloned().ok_or_else(|| {
                    AutorunError::InvalidConfig(format!("network profile `{key}` not found"))
                })?;
                (Some(key.to_string()), entry, true)
            }
        };

        let interfaces = self.probe.list_interfaces();
        let result = evaluate_network_profile_with_probe(
            &target_entry,
            &interfaces,
            Duration::from_millis(DEFAULT_PROBE_TIMEOUT_MS),
            self.probe.as_ref(),
        )
        .await;

        if cache_as_saved
            && let Some(key) = target_name
            && self.probe.list_interfaces().as_slice() == interfaces.as_slice()
        {
            let checked_mono = self.clock.now_mono();
            let mut cache = self.network_eval_cache.write().await;
            if cache.last_interfaces.as_slice() != interfaces.as_slice() {
                cache.entries.clear();
                cache.last_interfaces = interfaces;
            }
            cache
                .entries
                .insert(key, (checked_mono, target_entry, result.clone()));
        }

        Ok(result)
    }
}
