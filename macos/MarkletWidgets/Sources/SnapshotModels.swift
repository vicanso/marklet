import Darwin
import Foundation

struct DaemonDiscoveryFile: Codable, Sendable {
    let pid: UInt32
    let url: String
    let port: UInt16
    let startedAt: String?

    enum CodingKeys: String, CodingKey {
        case pid
        case url
        case port
        case startedAt = "started_at"
    }
}

struct WidgetWorkspaceSummary: Codable, Identifiable, Sendable {
    let id: String
    let name: String
}

struct WidgetNeedsMeItem: Codable, Identifiable, Sendable {
    let kind: String
    let id: String
    let traceId: String
    let workspaceId: String
    let workspaceName: String
    let workflowName: String
    let workflowTitle: String?
    let subject: String
    let expiresAt: String
    let createdAt: String
    let deepLinkUrl: String

    var displayWorkflow: String {
        let trimmed = workflowTitle?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return trimmed.isEmpty ? workflowName : trimmed
    }
}

struct WidgetRunItem: Codable, Identifiable, Sendable {
    let traceId: String
    let workspaceId: String
    let workspaceName: String
    let workflowName: String
    let workflowTitle: String?
    let status: String
    let startedAt: String
    let finishedAt: String?
    let latencyMs: UInt64
    let error: String?
    let deepLinkUrl: String

    var id: String { traceId }

    var displayWorkflow: String {
        let trimmed = workflowTitle?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return trimmed.isEmpty ? workflowName : trimmed
    }
}

struct WidgetProblemItem: Codable, Identifiable, Sendable {
    let kind: String
    let workspaceId: String
    let workspaceName: String
    let title: String
    let subtitle: String?
    let updatedAt: String?
    let deepLinkUrl: String

    var id: String { "\(workspaceId):\(kind):\(title)" }
}

struct WidgetPulseSection: Codable, Sendable {
    let needsMe: [WidgetNeedsMeItem]
    let runningRuns: [WidgetRunItem]
    let problems: [WidgetProblemItem]
    let recentFinished: [WidgetRunItem]

    static let empty = WidgetPulseSection(
        needsMe: [],
        runningRuns: [],
        problems: [],
        recentFinished: []
    )
}

struct WidgetQuickRunItem: Codable, Identifiable, Sendable {
    let id: String
    let title: String
    let workflow: String
    let workspaceId: String
    let workspaceName: String
    let pinned: Bool
    let useClipboard: Bool
    let canDirectRun: Bool
    let deepLinkUrl: String
}

struct WidgetDailyPoint: Codable, Identifiable, Sendable {
    let date: String
    let runs: Int
    let failedRuns: Int
    let totalTokens: UInt64

    var id: String { date }
}

struct WidgetUsageSlice: Codable, Sendable {
    let totalRuns: Int
    let completedRuns: Int
    let failedRuns: Int
    let successRatePct: Int?
    let totalTokens: UInt64
    let promptTokens: UInt64
    let completionTokens: UInt64
    let estimatedCostUsd: Double
    let estimatedCostCny: Double
    let daily: [WidgetDailyPoint]

    static let empty = WidgetUsageSlice(
        totalRuns: 0,
        completedRuns: 0,
        failedRuns: 0,
        successRatePct: nil,
        totalTokens: 0,
        promptTokens: 0,
        completionTokens: 0,
        estimatedCostUsd: 0,
        estimatedCostCny: 0,
        daily: []
    )
}

struct WidgetRefreshBinding: Codable, Sendable {
    let name: String
}

struct WidgetListItem: Codable, Identifiable, Sendable {
    let id: String?
    let title: String
    let subtitle: String?
    let trailing: String?
    let badge: String?
    let tone: String?
    let url: String?

    var stableId: String { id ?? "\(title)-\(subtitle ?? "")-\(trailing ?? "")" }
}

struct WidgetMetricItem: Codable, Identifiable, Sendable {
    let label: String
    let value: String
    let delta: String?
    let hint: String?
    let tone: String?
    let sparkline: [Double]?
    let url: String?

    var id: String { label }
}

struct WidgetStatusItem: Codable, Identifiable, Sendable {
    let label: String
    let state: String
    let detail: String?
    let checkedAt: String?
    let url: String?

    var id: String { label }
}

struct WidgetCardSpec: Codable, Sendable {
    let template: String
    let title: String
    let subtitle: String?
    let icon: String?
    let tone: String?
    let badge: String?
    let url: String?
    let staleAfter: String?
    let refreshWorkflow: WidgetRefreshBinding?
    let items: [WidgetListItem]?
    let emptyText: String?
    let metrics: [WidgetMetricItem]?
    let statuses: [WidgetStatusItem]?
    let summary: String?
    let headline: String?
    let body: String?
    let bullets: [String]?
    let footer: String?
}

struct WidgetCardRecord: Codable, Identifiable, Sendable {
    let workspaceId: String
    let workspaceName: String?
    let widgetId: String
    let compositeId: String
    let spec: WidgetCardSpec
    let staleAfterMs: UInt64?
    let createdAt: String
    let updatedAt: String

    var id: String { compositeId }

    var displayWorkspace: String {
        let trimmed = workspaceName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return trimmed.isEmpty ? workspaceId : trimmed
    }

    func isStale(now: Date = Date()) -> Bool {
        guard let ms = staleAfterMs, ms > 0,
              let updated = WidgetFormatters.parseISO8601(updatedAt) else {
            return false
        }
        return now.timeIntervalSince(updated) * 1000.0 > Double(ms)
    }
}

struct WidgetSnapshotPayload: Codable, Sendable {
    let schemaVersion: UInt32
    let generatedAt: String
    let daemonPid: UInt32?
    let daemonUrl: String?
    let language: String
    let workspaces: [WidgetWorkspaceSummary]
    let pulse: WidgetPulseSection
    let quickRuns: [WidgetQuickRunItem]
    let usage: [String: WidgetUsageSlice]
    let customCards: [WidgetCardRecord]

    static let empty = WidgetSnapshotPayload(
        schemaVersion: 1,
        generatedAt: "",
        daemonPid: nil,
        daemonUrl: nil,
        language: WidgetFormatters.systemIsChinese() ? "zh" : "en",
        workspaces: [],
        pulse: .empty,
        quickRuns: [],
        usage: [:],
        customCards: []
    )
}

struct LoadedWidgetSnapshot: Sendable {
    let payload: WidgetSnapshotPayload
    let isOnline: Bool
    let hasSnapshot: Bool

    static let placeholder = LoadedWidgetSnapshot(
        payload: WidgetSnapshotPayload(
            schemaVersion: 1,
            generatedAt: ISO8601DateFormatter().string(from: Date()),
            daemonPid: nil,
            daemonUrl: nil,
            language: WidgetFormatters.systemIsChinese() ? "zh" : "en",
            workspaces: [WidgetWorkspaceSummary(id: "starter", name: "Starter Workspace")],
            pulse: WidgetPulseSection(
                needsMe: [
                    WidgetNeedsMeItem(
                        kind: "approval",
                        id: "apr_sample",
                        traceId: "trc_sample",
                        workspaceId: "starter",
                        workspaceName: "Starter Workspace",
                        workflowName: "after_sale_qa",
                        workflowTitle: "After-Sale QA",
                        subject: "crm.issue_refund",
                        expiresAt: ISO8601DateFormatter().string(from: Date().addingTimeInterval(3600)),
                        createdAt: ISO8601DateFormatter().string(from: Date()),
                        deepLinkUrl: "marklet://overview"
                    )
                ],
                runningRuns: [],
                problems: [],
                recentFinished: [
                    WidgetRunItem(
                        traceId: "trc_prev",
                        workspaceId: "starter",
                        workspaceName: "Starter Workspace",
                        workflowName: "ops_diagnose",
                        workflowTitle: "Ops Diagnose",
                        status: "completed",
                        startedAt: ISO8601DateFormatter().string(from: Date().addingTimeInterval(-180)),
                        finishedAt: ISO8601DateFormatter().string(from: Date().addingTimeInterval(-172)),
                        latencyMs: 2400,
                        error: nil,
                        deepLinkUrl: "marklet://overview"
                    )
                ]
            ),
            quickRuns: [
                WidgetQuickRunItem(
                    id: "sample_1",
                    title: "Daily Ops Health",
                    workflow: "ops_diagnose",
                    workspaceId: "starter",
                    workspaceName: "Starter Workspace",
                    pinned: true,
                    useClipboard: false,
                    canDirectRun: true,
                    deepLinkUrl: "marklet://overview"
                )
            ],
            usage: [
                "all:7d": WidgetUsageSlice(
                    totalRuns: 42,
                    completedRuns: 40,
                    failedRuns: 2,
                    successRatePct: 95,
                    totalTokens: 128_400,
                    promptTokens: 96_000,
                    completionTokens: 32_400,
                    estimatedCostUsd: 1.42,
                    estimatedCostCny: 0,
                    daily: [
                        WidgetDailyPoint(date: "1", runs: 5, failedRuns: 0, totalTokens: 12000),
                        WidgetDailyPoint(date: "2", runs: 8, failedRuns: 1, totalTokens: 21000),
                        WidgetDailyPoint(date: "3", runs: 6, failedRuns: 0, totalTokens: 15000),
                        WidgetDailyPoint(date: "4", runs: 9, failedRuns: 0, totalTokens: 28000),
                        WidgetDailyPoint(date: "5", runs: 7, failedRuns: 1, totalTokens: 19000),
                        WidgetDailyPoint(date: "6", runs: 7, failedRuns: 0, totalTokens: 33400),
                    ]
                )
            ],
            customCards: [
                WidgetCardRecord(
                    workspaceId: "starter",
                    workspaceName: "Starter Workspace",
                    widgetId: "my_todos",
                    compositeId: "starter:my_todos",
                    spec: WidgetCardSpec(
                        template: "list",
                        title: "My Todos",
                        subtitle: "Open tasks",
                        icon: "checklist",
                        tone: "info",
                        badge: "3",
                        url: "marklet://overview",
                        staleAfter: nil,
                        refreshWorkflow: nil,
                        items: [
                            WidgetListItem(id: "1", title: "Review refund gate", subtitle: "InProgress", trailing: "10m", badge: nil, tone: "info", url: nil),
                            WidgetListItem(id: "2", title: "Verify deployment metrics", subtitle: "Today", trailing: "1h", badge: nil, tone: "success", url: nil),
                        ],
                        emptyText: nil,
                        metrics: nil,
                        statuses: nil,
                        summary: nil,
                        headline: nil,
                        body: nil,
                        bullets: nil,
                        footer: nil
                    ),
                    staleAfterMs: nil,
                    createdAt: ISO8601DateFormatter().string(from: Date()),
                    updatedAt: ISO8601DateFormatter().string(from: Date())
                )
            ]
        ),
        isOnline: true,
        hasSnapshot: true
    )
}

enum WidgetDataStore {
    static func realHomeDirectoryURL() -> URL? {
        if let pw = getpwuid(getuid()), let dir = pw.pointee.pw_dir {
            let path = String(cString: dir)
            if !path.isEmpty {
                return URL(fileURLWithPath: path, isDirectory: true)
            }
        }
        return nil
    }

    static func resolveMarkletHomeURL() -> URL? {
        guard let home = realHomeDirectoryURL() else { return nil }
        let prod = home.appendingPathComponent(".marklet", isDirectory: true)
        let dev = home.appendingPathComponent(".marklet-dev", isDirectory: true)
        let fm = FileManager.default
        if fm.fileExists(atPath: prod.appendingPathComponent("daemon.json").path)
            || fm.fileExists(atPath: prod.appendingPathComponent("widgets/snapshot.json").path) {
            return prod
        }
        if fm.fileExists(atPath: dev.appendingPathComponent("daemon.json").path)
            || fm.fileExists(atPath: dev.appendingPathComponent("widgets/snapshot.json").path) {
            return dev
        }
        return prod
    }

    private static func readDaemonDiscovery(markletHome: URL) -> DaemonDiscoveryFile? {
        let path = markletHome.appendingPathComponent("daemon.json")
        guard let data = try? Data(contentsOf: path) else { return nil }
        return try? JSONDecoder().decode(DaemonDiscoveryFile.self, from: data)
    }

    private static func ephemeralSession(timeout: TimeInterval) -> URLSession {
        let cfg = URLSessionConfiguration.ephemeral
        cfg.timeoutIntervalForRequest = timeout
        cfg.timeoutIntervalForResource = timeout
        cfg.requestCachePolicy = .reloadIgnoringLocalCacheData
        return URLSession(configuration: cfg)
    }

    static func loadSnapshot() async -> LoadedWidgetSnapshot {
        guard let home = resolveMarkletHomeURL() else {
            return LoadedWidgetSnapshot(payload: .empty, isOnline: false, hasSnapshot: false)
        }

        if let discovery = readDaemonDiscovery(markletHome: home),
           let base = URL(string: discovery.url) {
            let url = base.appendingPathComponent("api/v1/widgets/snapshot")
            var req = URLRequest(url: url)
            req.httpMethod = "GET"
            req.timeoutInterval = 1.2
            do {
                let (data, resp) = try await ephemeralSession(timeout: 1.4).data(for: req)
                if let http = resp as? HTTPURLResponse, (200..<300).contains(http.statusCode) {
                    struct Wrapper: Decodable {
                        let snapshot: WidgetSnapshotPayload
                    }
                    if let decoded = try? JSONDecoder().decode(Wrapper.self, from: data) {
                        return LoadedWidgetSnapshot(payload: decoded.snapshot, isOnline: true, hasSnapshot: true)
                    }
                }
            } catch {
                // Daemon unreachable; fall back cleanly to persisted offline snapshot
            }
        }

        let snapPath = home.appendingPathComponent("widgets/snapshot.json")
        if let data = try? Data(contentsOf: snapPath),
           let payload = try? JSONDecoder().decode(WidgetSnapshotPayload.self, from: data) {
            return LoadedWidgetSnapshot(payload: payload, isOnline: false, hasSnapshot: true)
        }

        return LoadedWidgetSnapshot(payload: .empty, isOnline: false, hasSnapshot: false)
    }

    @discardableResult
    static func postDaemonJSON(path: String, body: [String: Any], timeout: TimeInterval = 5.0) async -> Bool {
        guard let home = resolveMarkletHomeURL(),
              let discovery = readDaemonDiscovery(markletHome: home),
              let base = URL(string: discovery.url) else {
            return false
        }
        let clean = path.hasPrefix("/") ? String(path.dropFirst()) : path
        let url = base.appendingPathComponent(clean)
        var req = URLRequest(url: url)
        req.httpMethod = "POST"
        req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        req.timeoutInterval = timeout
        guard let bodyData = try? JSONSerialization.data(withJSONObject: body) else {
            return false
        }
        req.httpBody = bodyData
        do {
            let (_, resp) = try await ephemeralSession(timeout: timeout + 0.5).data(for: req)
            guard let http = resp as? HTTPURLResponse else { return false }
            return (200..<300).contains(http.statusCode)
        } catch {
            return false
        }
    }
}

enum WidgetFormatters {
    static func systemIsChinese() -> Bool {
        let first = Locale.preferredLanguages.first?.lowercased() ?? "en"
        return first.hasPrefix("zh")
    }

    static func tr(_ en: String, _ zh: String, lang: String) -> String {
        lang == "zh" ? zh : en
    }

    static func safeWidgetURL(_ raw: String?) -> URL? {
        guard let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines),
              !trimmed.isEmpty,
              let url = URL(string: trimmed),
              let scheme = url.scheme?.lowercased(),
              scheme == "marklet" || scheme == "https" || scheme == "http" else {
            return nil
        }
        return url
    }

    static func parseISO8601(_ raw: String?) -> Date? {
        guard let s = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !s.isEmpty else {
            return nil
        }
        let withFrac = ISO8601DateFormatter()
        withFrac.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        if let d = withFrac.date(from: s) {
            return d
        }
        let standard = ISO8601DateFormatter()
        standard.formatOptions = [.withInternetDateTime]
        return standard.date(from: s)
    }

    static func relativePast(_ raw: String?, lang: String, now: Date = Date()) -> String {
        guard let dt = parseISO8601(raw) else { return "" }
        let diffSec = max(0, Int(now.timeIntervalSince(dt)))
        if diffSec < 60 { return tr("just now", "刚刚", lang: lang) }
        let mins = diffSec / 60
        if mins < 60 { return tr("\(mins)m", "\(mins)分钟", lang: lang) }
        let hours = mins / 60
        if hours < 24 { return tr("\(hours)h", "\(hours)小时", lang: lang) }
        let days = hours / 24
        return tr("\(days)d", "\(days)天", lang: lang)
    }

    static func deadlineRemaining(_ raw: String?, lang: String, now: Date = Date()) -> (label: String, isUrgent: Bool) {
        guard let exp = parseISO8601(raw) else { return ("", false) }
        let remSec = Int(exp.timeIntervalSince(now))
        if remSec <= 0 {
            return (tr("Expired", "已过期", lang: lang), true)
        }
        let isUrgent = remSec < 3600
        if remSec < 60 {
            return (tr("<1m", "<1分钟", lang: lang), true)
        }
        let mins = remSec / 60
        if mins < 60 {
            return (tr("\(mins)m left", "剩\(mins)分", lang: lang), true)
        }
        let hours = mins / 60
        if hours < 24 {
            return (tr("\(hours)h left", "剩\(hours)小时", lang: lang), isUrgent)
        }
        let days = hours / 24
        return (tr("\(days)d left", "剩\(days)天", lang: lang), false)
    }

    static func compactTokens(_ n: UInt64) -> String {
        if n >= 1_000_000 {
            return String(format: "%.1fM", Double(n) / 1_000_000.0)
        }
        if n >= 1_000 {
            return String(format: "%.1fk", Double(n) / 1_000.0)
        }
        return "\(n)"
    }

    static func duration(_ ms: UInt64) -> String {
        if ms < 1000 { return "\(ms)ms" }
        let sec = Double(ms) / 1000.0
        if sec < 60 { return String(format: "%.1fs", sec) }
        let mins = Int(sec) / 60
        let rem = Int(sec) % 60
        return "\(mins)m\(rem)s"
    }
}
