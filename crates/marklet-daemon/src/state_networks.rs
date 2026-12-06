use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use marklet_core::config::networks::{
    evaluate_network_profile, list_active_local_interfaces, load_networks_file,
    networks_file_path, parse_networks_yaml, save_networks_file, serialize_networks_yaml,
    validate_network_profile, LocalNetInterface, NetworkProfileEntry, NetworkProfileTestResult,
    NetworksYamlFile, DEFAULT_PROBE_TIMEOUT_MS, GLOBAL_NETWORKS_REL_PATH,
};
use marklet_core::config::workflow::parse_workflow_markdown;
use marklet_core::engine::events::RunEvent;

use crate::types::{NetworkProfileOverviewItem, NetworksOverview, ScheduleNetworkStatus};
use crate::DaemonState;

const NETWORK_EVAL_CACHE_TTL: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(crate) struct NetworkEvalCache {
    pub last_interfaces: Vec<LocalNetInterface>,
    pub entries: HashMap<String, (Instant, NetworkProfileEntry, NetworkProfileTestResult)>,
}

impl DaemonState {
    pub(crate) fn load_networks_yaml_best_effort(&self) -> NetworksYamlFile {
        load_networks_file(&self.marklet_home)
            .map(|(file, _)| file)
            .unwrap_or_default()
    }

    pub(crate) fn load_configured_network_names(&self) -> HashSet<String> {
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
        let ws_ids: Vec<String> = self.runtimes.read().await.keys().cloned().collect();
        for workspace_id in ws_ids {
            let _ = self
                .events_tx
                .send(RunEvent::WorkspaceChanged { workspace_id });
        }
    }

    pub(crate) async fn evaluate_cached_network_profile(
        &self,
        name: &str,
        entry: &NetworkProfileEntry,
        interfaces: &[LocalNetInterface],
    ) -> NetworkProfileTestResult {
        {
            let mut cache = self.network_eval_cache.write().await;
            if cache.last_interfaces.as_slice() != interfaces {
                cache.entries.clear();
                cache.last_interfaces = interfaces.to_vec();
            }
            if let Some((checked_at, cached_entry, cached_res)) = cache.entries.get(name)
                && cached_entry == entry
                && checked_at.elapsed() < NETWORK_EVAL_CACHE_TTL
            {
                return cached_res.clone();
            }
        }

        let result = evaluate_network_profile(
            entry,
            interfaces,
            Duration::from_millis(DEFAULT_PROBE_TIMEOUT_MS),
        )
        .await;

        let mut cache = self.network_eval_cache.write().await;
        if cache.last_interfaces.as_slice() != interfaces {
            cache.entries.clear();
            cache.last_interfaces = interfaces.to_vec();
        }
        cache.entries.insert(
            name.to_string(),
            (Instant::now(), entry.clone(), result.clone()),
        );
        result
    }

    pub(crate) async fn evaluate_schedule_network_gate(
        &self,
        networks_file: &NetworksYamlFile,
        required: &[String],
        interfaces: &[LocalNetInterface],
    ) -> (Option<ScheduleNetworkStatus>, Option<String>, Vec<String>) {
        if required.is_empty() {
            return (None, None, Vec::new());
        }

        let mut unconfigured = Vec::new();
        for net_name in required {
            if !networks_file.networks.contains_key(net_name) {
                unconfigured.push(net_name.clone());
            }
        }

        for net_name in required {
            let Some(entry) = networks_file.networks.get(net_name) else {
                continue;
            };
            let res = self
                .evaluate_cached_network_profile(net_name, entry, interfaces)
                .await;
            if res.matched {
                return (
                    Some(ScheduleNetworkStatus::Matched),
                    Some(net_name.clone()),
                    unconfigured,
                );
            }
        }

        if !unconfigured.is_empty() {
            (Some(ScheduleNetworkStatus::Unconfigured), None, unconfigured)
        } else {
            (Some(ScheduleNetworkStatus::Waiting), None, Vec::new())
        }
    }

    async fn collect_network_references(&self) -> BTreeMap<String, Vec<String>> {
        let mut refs: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let Ok(workspaces) = self.store.list_workspaces().await else {
            return refs;
        };
        for ws in workspaces {
            let wf_dir = Path::new(&ws.path).join("workflows");
            let Ok(entries) = std::fs::read_dir(&wf_dir) else {
                continue;
            };
            for entry in entries.flatten() {
                if entry.path().extension().and_then(|x| x.to_str()) != Some("md") {
                    continue;
                }
                let Ok(raw) = std::fs::read_to_string(entry.path()) else {
                    continue;
                };
                let Ok(parsed) = parse_workflow_markdown(&raw) else {
                    continue;
                };
                let Some(sched) = parsed.schedule else {
                    continue;
                };
                for net_name in sched.network {
                    refs.entry(net_name)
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
        let interfaces = list_active_local_interfaces();
        let refs = self.collect_network_references().await;

        let mut items = Vec::with_capacity(file.networks.len());
        for (name, entry) in file.networks {
            let status = self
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

    /// Returns configured global network profiles, local active interfaces, and cached match states.
    pub async fn get_networks_overview(&self) -> Result<NetworksOverview, String> {
        let (file, raw_yaml) = {
            let _guard = self.networks_lock.lock().await;
            let path = networks_file_path(&self.marklet_home);
            let raw = match std::fs::read_to_string(&path) {
                Ok(content) => content,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
                Err(err) => {
                    return Err(format!(
                        "failed to read networks config `{}`: {err}",
                        path.display()
                    ))
                }
            };
            let parsed = if raw.trim().is_empty() {
                NetworksYamlFile::default()
            } else {
                parse_networks_yaml(&raw, GLOBAL_NETWORKS_REL_PATH)?
            };
            let effective_raw = if raw.trim().is_empty() {
                serialize_networks_yaml(&parsed)?
            } else {
                raw
            };
            (parsed, effective_raw)
        };
        Ok(self.build_networks_overview(file, raw_yaml).await)
    }

    /// Validates and saves raw `<marklet_home>/config/networks.yaml`.
    pub async fn save_networks_yaml(&self, raw_yaml: &str) -> Result<NetworksOverview, String> {
        let parsed = parse_networks_yaml(raw_yaml, GLOBAL_NETWORKS_REL_PATH)?;
        let saved = {
            let _guard = self.networks_lock.lock().await;
            let (saved, _) = save_networks_file(&self.marklet_home, &parsed)?;
            saved
        };
        self.invalidate_network_cache_and_notify().await;
        let canonical_yaml = serialize_networks_yaml(&saved)?;
        Ok(self.build_networks_overview(saved, canonical_yaml).await)
    }

    /// Inserts or updates a named network profile inside `<marklet_home>/config/networks.yaml`.
    pub async fn upsert_network_profile(
        &self,
        previous_name: Option<&str>,
        name: &str,
        entry: NetworkProfileEntry,
    ) -> Result<NetworksOverview, String> {
        let trimmed_name = name.trim().to_string();
        let clean_entry = validate_network_profile(&trimmed_name, &entry)?;
        let prev_trimmed = previous_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        let saved = {
            let _guard = self.networks_lock.lock().await;
            let (mut file, _) = load_networks_file(&self.marklet_home)?;
            let renaming = prev_trimmed.as_deref() != Some(trimmed_name.as_str());
            if prev_trimmed.is_none() && file.networks.contains_key(&trimmed_name) {
                return Err(format!(
                    "network profile `{trimmed_name}` already exists"
                ));
            }
            if let Some(prev) = &prev_trimmed
                && renaming
            {
                if file.networks.contains_key(&trimmed_name) {
                    return Err(format!(
                        "cannot rename `{prev}` to `{trimmed_name}`: profile already exists"
                    ));
                }
                file.networks.remove(prev);
            }
            file.networks.insert(trimmed_name, clean_entry);
            let (saved, _) = save_networks_file(&self.marklet_home, &file)?;
            saved
        };

        self.invalidate_network_cache_and_notify().await;
        let canonical_yaml = serialize_networks_yaml(&saved)?;
        Ok(self.build_networks_overview(saved, canonical_yaml).await)
    }

    /// Deletes a named network profile from `<marklet_home>/config/networks.yaml`.
    pub async fn delete_network_profile(&self, name: &str) -> Result<NetworksOverview, String> {
        let trimmed = name.trim();
        let saved = {
            let _guard = self.networks_lock.lock().await;
            let (mut file, _) = load_networks_file(&self.marklet_home)?;
            if file.networks.remove(trimmed).is_none() {
                return Err(format!("network profile `{trimmed}` not found"));
            }
            let (saved, _) = save_networks_file(&self.marklet_home, &file)?;
            saved
        };

        self.invalidate_network_cache_and_notify().await;
        let canonical_yaml = serialize_networks_yaml(&saved)?;
        Ok(self.build_networks_overview(saved, canonical_yaml).await)
    }

    /// Runs an uncached live evaluation against either a saved profile name or a draft profile.
    pub async fn test_network_profile(
        &self,
        name: Option<&str>,
        profile: Option<NetworkProfileEntry>,
    ) -> Result<NetworkProfileTestResult, String> {
        let trimmed_name = name.map(str::trim).filter(|s| !s.is_empty());
        let (target_name, target_entry, cache_as_saved) = match profile {
            Some(draft) => {
                let validation_name = trimmed_name.unwrap_or("draft");
                let clean = validate_network_profile(validation_name, &draft)?;
                (trimmed_name.map(ToString::to_string), clean, false)
            }
            None => {
                let key = trimmed_name
                    .ok_or_else(|| "either `name` or `profile` must be supplied".to_string())?;
                let file = {
                    let _guard = self.networks_lock.lock().await;
                    load_networks_file(&self.marklet_home)?.0
                };
                let entry = file
                    .networks
                    .get(key)
                    .cloned()
                    .ok_or_else(|| format!("network profile `{key}` not found"))?;
                (Some(key.to_string()), entry, true)
            }
        };

        let interfaces = list_active_local_interfaces();
        let result = evaluate_network_profile(
            &target_entry,
            &interfaces,
            Duration::from_millis(DEFAULT_PROBE_TIMEOUT_MS),
        )
        .await;

        if cache_as_saved
            && let Some(key) = target_name
        {
            let mut cache = self.network_eval_cache.write().await;
            if cache.last_interfaces.as_slice() != interfaces.as_slice() {
                cache.entries.clear();
                cache.last_interfaces = interfaces;
            }
            cache
                .entries
                .insert(key, (Instant::now(), target_entry, result.clone()));
        }

        Ok(result)
    }
}
