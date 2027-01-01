import AppIntents
import Foundation
import WidgetKit

struct WorkspaceScopeEntity: AppEntity, Sendable {
    static var typeDisplayRepresentation: TypeDisplayRepresentation = "Workspace"
    static var defaultQuery = WorkspaceScopeQuery()

    var id: String
    var name: String

    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(title: "\(name)")
    }
}

struct WorkspaceScopeQuery: EntityQuery {
    func defaultResult() async -> WorkspaceScopeEntity? {
        WorkspaceScopeEntity(id: "all", name: "All Workspaces")
    }

    func entities(for identifiers: [String]) async throws -> [WorkspaceScopeEntity] {
        let all = try await suggestedEntities()
        let byId = Dictionary(uniqueKeysWithValues: all.map { ($0.id, $0) })
        return identifiers.compactMap { byId[$0] }
    }

    func suggestedEntities() async throws -> [WorkspaceScopeEntity] {
        let loaded = await WidgetDataStore.loadSnapshot()
        let lang = loaded.payload.language
        var items = [
            WorkspaceScopeEntity(
                id: "all",
                name: WidgetFormatters.tr("All Workspaces", "全部工作区", lang: lang)
            )
        ]
        for ws in loaded.payload.workspaces {
            items.append(WorkspaceScopeEntity(id: ws.id, name: ws.name))
        }
        return items
    }
}

enum UsageRangeOption: String, AppEnum, Sendable {
    case h24 = "24h"
    case d7 = "7d"
    case d30 = "30d"

    static var typeDisplayRepresentation: TypeDisplayRepresentation = "Range"
    static var caseDisplayRepresentations: [UsageRangeOption: DisplayRepresentation] = [
        .h24: "24h",
        .d7: "7d",
        .d30: "30d",
    ]
}

struct CustomCardEntity: AppEntity, Sendable {
    static var typeDisplayRepresentation: TypeDisplayRepresentation = "Widget Card"
    static var defaultQuery = CustomCardQuery()

    var id: String
    var title: String
    var workspaceName: String

    var displayRepresentation: DisplayRepresentation {
        DisplayRepresentation(
            title: "\(title)",
            subtitle: "\(workspaceName)"
        )
    }
}

struct CustomCardQuery: EntityQuery {
    func defaultResult() async -> CustomCardEntity? {
        try? await suggestedEntities().first
    }

    func entities(for identifiers: [String]) async throws -> [CustomCardEntity] {
        let all = try await suggestedEntities()
        let byId = Dictionary(uniqueKeysWithValues: all.map { ($0.id, $0) })
        return identifiers.compactMap { byId[$0] }
    }

    func suggestedEntities() async throws -> [CustomCardEntity] {
        let loaded = await WidgetDataStore.loadSnapshot()
        return loaded.payload.customCards.map { card in
            CustomCardEntity(
                id: card.compositeId,
                title: card.spec.title,
                workspaceName: card.displayWorkspace
            )
        }
    }
}

struct PulseConfigIntent: WidgetConfigurationIntent {
    static var title: LocalizedStringResource = "Marklet Pulse"
    static var description: IntentDescription = "Shows pending approvals, human inputs, running workflows, and alerts."

    @Parameter(title: "Workspace")
    var workspace: WorkspaceScopeEntity?

    init() {}
}

struct QuickRunsConfigIntent: WidgetConfigurationIntent {
    static var title: LocalizedStringResource = "Quick Runs"
    static var description: IntentDescription = "Launch pinned Quick-Run presets from your desktop."

    @Parameter(title: "Workspace")
    var workspace: WorkspaceScopeEntity?

    init() {}
}

struct UsageConfigIntent: WidgetConfigurationIntent {
    static var title: LocalizedStringResource = "Usage & Activity"
    static var description: IntentDescription = "Shows run success rate, tokens, cost, and trend."

    @Parameter(title: "Workspace")
    var workspace: WorkspaceScopeEntity?

    @Parameter(title: "Range", default: .d7)
    var range: UsageRangeOption

    init() {
        self.range = .d7
    }
}

struct CustomCardConfigIntent: WidgetConfigurationIntent {
    static var title: LocalizedStringResource = "Custom Card"
    static var description: IntentDescription = "Choose a workflow-published custom card."

    @Parameter(title: "Card")
    var card: CustomCardEntity?

    init() {}
}

struct ReloadWidgetsIntent: AppIntent {
    static var title: LocalizedStringResource = "Refresh Widgets"
    static var description: IntentDescription = "Reloads Marklet widget timelines."

    init() {}

    func perform() async throws -> some IntentResult {
        _ = await WidgetDataStore.postDaemonJSON(path: "/api/v1/widgets/reload", body: [:], timeout: 3.0)
        WidgetCenter.shared.reloadAllTimelines()
        return .result()
    }
}

struct RunQuickPresetIntent: AppIntent {
    static var title: LocalizedStringResource = "Run Quick Preset"
    static var description: IntentDescription = "Runs a pinned Marklet preset directly in the background."

    @Parameter(title: "Preset ID")
    var presetId: String

    init() {
        self.presetId = ""
    }

    init(presetId: String) {
        self.presetId = presetId
    }

    func perform() async throws -> some IntentResult {
        let trimmed = presetId.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty {
            _ = await WidgetDataStore.postDaemonJSON(
                path: "/api/v1/widgets/actions/run-preset",
                body: ["preset_id": trimmed],
                timeout: 4.0
            )
            WidgetCenter.shared.reloadAllTimelines()
        }
        return .result()
    }
}

struct RefreshCustomCardIntent: AppIntent {
    static var title: LocalizedStringResource = "Sync Card"
    static var description: IntentDescription = "Runs the card's bound sync workflow and updates the card."

    @Parameter(title: "Workspace ID")
    var workspaceId: String

    @Parameter(title: "Widget ID")
    var widgetId: String

    init() {
        self.workspaceId = ""
        self.widgetId = ""
    }

    init(workspaceId: String, widgetId: String) {
        self.workspaceId = workspaceId
        self.widgetId = widgetId
    }

    func perform() async throws -> some IntentResult {
        let ws = workspaceId.trimmingCharacters(in: .whitespacesAndNewlines)
        let wid = widgetId.trimmingCharacters(in: .whitespacesAndNewlines)
        if !ws.isEmpty && !wid.isEmpty {
            _ = await WidgetDataStore.postDaemonJSON(
                path: "/api/v1/widgets/actions/refresh-card",
                body: ["workspace_id": ws, "widget_id": wid],
                timeout: 9.0
            )
            WidgetCenter.shared.reloadAllTimelines()
        }
        return .result()
    }
}
