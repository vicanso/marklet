use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use marklet_core::config::networks::{NetworkProfileEntry, NetworkProfileTestResult};
use serde::Deserialize;
use serde_json::Value;

use crate::{DaemonState, NetworksOverview};

use super::api_err;

#[derive(Deserialize)]
pub(super) struct SaveNetworksYamlBody {
    raw_yaml: String,
}

#[derive(Deserialize)]
pub(super) struct UpsertNetworkProfileBody {
    #[serde(default)]
    previous_name: Option<String>,
    name: String,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    cidrs: Vec<String>,
    #[serde(default)]
    probes: Vec<String>,
    #[serde(default)]
    exclude_vpn: bool,
}

#[derive(Deserialize)]
pub(super) struct TestNetworkProfileBody {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    profile: Option<NetworkProfileEntry>,
}

pub(super) async fn get_networks_route(
    State(state): State<Arc<DaemonState>>,
) -> Result<Json<NetworksOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .get_networks_overview()
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

pub(super) async fn save_networks_yaml_route(
    State(state): State<Arc<DaemonState>>,
    Json(body): Json<SaveNetworksYamlBody>,
) -> Result<Json<NetworksOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .save_networks_yaml(&body.raw_yaml)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

pub(super) async fn upsert_network_profile_route(
    State(state): State<Arc<DaemonState>>,
    Json(body): Json<UpsertNetworkProfileBody>,
) -> Result<Json<NetworksOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .upsert_network_profile(
            body.previous_name.as_deref(),
            &body.name,
            NetworkProfileEntry {
                label: body.label,
                cidrs: body.cidrs,
                probes: body.probes,
                exclude_vpn: body.exclude_vpn,
            },
        )
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

pub(super) async fn delete_network_profile_route(
    State(state): State<Arc<DaemonState>>,
    Path(name): Path<String>,
) -> Result<Json<NetworksOverview>, (StatusCode, Json<Value>)> {
    let overview = state
        .delete_network_profile(&name)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(overview))
}

pub(super) async fn test_network_profile_route(
    State(state): State<Arc<DaemonState>>,
    Json(body): Json<TestNetworkProfileBody>,
) -> Result<Json<NetworkProfileTestResult>, (StatusCode, Json<Value>)> {
    let result = state
        .test_network_profile(body.name.as_deref(), body.profile)
        .await
        .map_err(|e| api_err(StatusCode::BAD_REQUEST, e))?;
    Ok(Json(result))
}
