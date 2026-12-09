# ADR-0014: Network-Gated Scheduled Workflows & Global Network Profiles

## Status
Accepted (2026-12-06). Decision 4 amended by [ADR-0017](./0017-wall-clock-schedule-catch-up.md) (persisted wall-clock catch-up; opt-in cron catch-up).

## Context
Scheduled **Workflows** often automate internal work (daily syncs, intranet checks, internal notifications) that should only execute when the user's machine is connected to a specific network such as the company LAN or corporate VPN. Storing internal CIDRs, private hostnames, or Wi-Fi SSIDs inside workspace repositories (`workflows/*.md` or `config/workspace.yaml`) risks leaking internal infrastructure details into Git and breaks portability across machines. Furthermore, macOS redacts Wi-Fi SSIDs without Location Services entitlements and misses wired docks or VPN-over-Ethernet topologies.

## Decision
1. **Schedule Precondition Gate (Not Event Triggering)**: Network constraints attach at the **Schedule** level (`schedule.network: "office"` or `["office", "lab"]`), acting as a precondition gate analogous to `Silent window`. Manual runs (`New run`, CLI `marklet run`, editor `Debug`), event triggers (`webhook`, `file_watch`), and **Background Services** (`Managed Services`) remain unrestricted.
2. **Standalone Machine-Local Global Profiles (`<marklet_home>/config/networks.yaml`)**: Named network profiles live in a dedicated global file `<marklet_home>/config/networks.yaml` managed through `Settings -> Networks` (`设置 -> 网络`). Once configured on a machine, every workspace's **Schedule Editor** can reference any profile by name, keeping workflow files Git-safe.
3. **Composable CIDR + Reachability Evaluation**:
   - Each profile defines `cidrs` (IPv4/IPv6 CIDR subnets), `probes` (`tcp://host:port`, `http://...`, `https://...`), and `exclude_vpn` (default `false`).
   - Evaluation takes OR within `cidrs`, OR within `probes`, and AND when both are specified: active local interface CIDRs are checked first in memory, short-circuiting with **zero probe traffic** when off-subnet.
   - HTTP/HTTPS probes bypass system proxies (`no_proxy`), do not follow redirects, validate TLS certificates on `https://`, and treat HTTP `1xx–4xx` responses (including intranet `401`/`403`/`302` gateways) as reachable.
   - When `exclude_vpn: true`, virtual tunnel interfaces (`utun*`, `tun*`, `tap*`, `ppp*`, `wg*`, `tailscale*`, `zt*`, and Windows PPP/tunnel/virtual adapters) are filtered out and outbound probe socket source IPs are verified against non-VPN interfaces.
   - Evaluation results are cached in the daemon for `30s` and invalidated immediately whenever local active interface IPs change.
4. **Overdue `every` Catch-Up vs Fixed `cron` Skip**:
   - When an interval (`every`) schedule is gated out by `schedule.network`, `last_interval_fire` is not advanced, so an overdue interval workflow runs immediately upon joining the matching network and resumes its cadence.
   - Fixed wall-clock `cron` schedules skip missed minutes without retroactive execution later in the day.
5. **Fail-Closed Runtime with Non-Blocking `Warning` Static Diagnostics**:
   - If a workflow references a profile name absent from `<marklet_home>/config/networks.yaml` (e.g., on CI or a freshly cloned laptop), runtime execution strictly refuses to fire, while `marklet check` and workflow validation emit a `Warning` (`UNKNOWN_SCHEDULE_NETWORK`) rather than a CI-breaking `Error`.

## Alternatives Considered
- **Wi-Fi SSID matching**: Rejected due to macOS `<redacted>` privacy gates without Location Services prompts and inability to represent wired docks or VPNs.
- **Per-workspace two-tier network configs in `config/workspace.yaml`**: Rejected in favor of a single dedicated `<marklet_home>/config/networks.yaml` so internal topology never accidentally enters Git repositories and users configure `office` once across all workspaces.
- **Network-change event triggers**: Rejected because event-driven fires on transient Wi-Fi flaps lack cron/interval cadence bounds; overdue interval catch-up over the 5s scheduler loop provides prompt execution upon arrival without bursty reconnect storms.

## Consequences
- Users configure internal network detection once in `Settings -> Networks` with live testing and active local interface inspection, then select profiles across any workspace.
- Overview auto-run health calmly distinguishes `Waiting for network: <name>` (neutral badge) from `Unconfigured network: <name>` (warning badge) without tripping error or token-budget alerts.
