import AppIntents
import SwiftUI
import WidgetKit

// MARK: - 1. Marklet Pulse

struct PulseEntry: TimelineEntry {
    let date: Date
    let workspaceId: String
    let workspaceTitle: String?
    let data: LoadedWidgetSnapshot
}

struct PulseProvider: AppIntentTimelineProvider {
    func placeholder(in context: Context) -> PulseEntry {
        PulseEntry(date: .now, workspaceId: "all", workspaceTitle: nil, data: .placeholder)
    }

    func snapshot(for configuration: PulseConfigIntent, in context: Context) async -> PulseEntry {
        if context.isPreview {
            return placeholder(in: context)
        }
        return await buildEntry(for: configuration)
    }

    func timeline(for configuration: PulseConfigIntent, in context: Context) async -> Timeline<PulseEntry> {
        let entry = await buildEntry(for: configuration)
        let interval: TimeInterval = entry.data.isOnline ? 300 : 900
        return Timeline(entries: [entry], policy: .after(Date().addingTimeInterval(interval)))
    }

    private func buildEntry(for configuration: PulseConfigIntent) async -> PulseEntry {
        let loaded = await WidgetDataStore.loadSnapshot()
        let chosenId = configuration.workspace?.id.trimmingCharacters(in: .whitespacesAndNewlines) ?? "all"
        let wsId = chosenId.isEmpty ? "all" : chosenId
        let wsTitle = wsId == "all"
            ? nil
            : (configuration.workspace?.name ?? loaded.payload.workspaces.first(where: { $0.id == wsId })?.name ?? wsId)
        return PulseEntry(date: .now, workspaceId: wsId, workspaceTitle: wsTitle, data: loaded)
    }
}

struct MarkletPulseWidget: Widget {
    let kind = "dev.marklet.widget.pulse"

    var body: some WidgetConfiguration {
        AppIntentConfiguration(kind: kind, intent: PulseConfigIntent.self, provider: PulseProvider()) { entry in
            PulseWidgetView(entry: entry)
                .containerBackground(.fill.tertiary, for: .widget)
        }
        .configurationDisplayName("Marklet Pulse")
        .description("Pending approvals, active runs, problems, and recent completions.")
        .supportedFamilies([.systemSmall, .systemMedium, .systemLarge])
    }
}

private struct PulseWidgetView: View {
    let entry: PulseEntry
    @Environment(\.widgetFamily) private var family

    private var lang: String { entry.data.payload.language }

    private var needsMe: [WidgetNeedsMeItem] {
        entry.data.payload.pulse.needsMe.filter { entry.workspaceId == "all" || $0.workspaceId == entry.workspaceId }
    }

    private var running: [WidgetRunItem] {
        entry.data.payload.pulse.runningRuns.filter { entry.workspaceId == "all" || $0.workspaceId == entry.workspaceId }
    }

    private var problems: [WidgetProblemItem] {
        entry.data.payload.pulse.problems.filter { entry.workspaceId == "all" || $0.workspaceId == entry.workspaceId }
    }

    private var recent: [WidgetRunItem] {
        entry.data.payload.pulse.recentFinished.filter { entry.workspaceId == "all" || $0.workspaceId == entry.workspaceId }
    }

    private var overviewURL: URL? {
        if entry.workspaceId != "all" {
            return URL(string: "marklet://overview?workspace=\(entry.workspaceId.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? entry.workspaceId)")
        }
        return URL(string: "marklet://overview")
    }

    var body: some View {
        if !entry.data.hasSnapshot {
            OfflineEmptyStateView(
                title: WidgetFormatters.tr("Marklet", "Marklet 工作台", lang: lang),
                subtitle: WidgetFormatters.tr("Open Marklet to start syncing workflow activity.", "打开 Marklet 即可自动同步工作流动态。", lang: lang),
                url: overviewURL
            )
        } else {
            switch family {
            case .systemSmall:
                smallView
            case .systemLarge:
                largeView
            default:
                mediumView
            }
        }
    }

    private var smallView: some View {
        VStack(alignment: .leading, spacing: 8) {
            WidgetHeaderBar(
                title: "Pulse",
                subtitle: entry.workspaceTitle,
                systemImage: "waveform.path.ecg",
                isOnline: entry.data.isOnline,
                lang: lang
            ) {
                Button(intent: ReloadWidgetsIntent()) {
                    Image(systemName: "arrow.clockwise")
                        .font(.system(size: 11, weight: .semibold))
                }
                .buttonStyle(.plain)
            }

            HStack(spacing: 10) {
                pulseCountCell(
                    value: needsMe.count,
                    label: WidgetFormatters.tr("Needs Me", "待处理", lang: lang),
                    tone: needsMe.isEmpty ? .secondary : .orange
                )
                pulseCountCell(
                    value: running.count,
                    label: WidgetFormatters.tr("Running", "运行中", lang: lang),
                    tone: running.isEmpty ? .secondary : .blue
                )
            }

            Spacer(minLength: 0)

            if let firstNeed = needsMe.first {
                Text("\(firstNeed.displayWorkflow) · \(firstNeed.subject)")
                    .font(.system(size: 11, weight: .medium))
                    .lineLimit(1)
            } else if let firstProb = problems.first {
                HStack(spacing: 4) {
                    Circle().fill(Color.red).frame(width: 6, height: 6)
                    Text(firstProb.title)
                        .font(.system(size: 11, weight: .medium))
                        .lineLimit(1)
                }
            } else {
                Text(WidgetFormatters.tr("All clear", "一切正常", lang: lang))
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
            }
        }
        .widgetURL(WidgetFormatters.safeWidgetURL(needsMe.first?.deepLinkUrl) ?? overviewURL)
    }

    private var mediumView: some View {
        VStack(alignment: .leading, spacing: 8) {
            WidgetHeaderBar(
                title: WidgetFormatters.tr("Marklet Pulse", "运行态总览", lang: lang),
                subtitle: entry.workspaceTitle,
                systemImage: "waveform.path.ecg",
                isOnline: entry.data.isOnline,
                lang: lang
            ) {
                HStack(spacing: 6) {
                    if !problems.isEmpty {
                        WidgetPillBadge(
                            text: WidgetFormatters.tr("\(problems.count) issue", "\(problems.count) 异常", lang: lang),
                            tone: "danger"
                        )
                    }
                    Button(intent: ReloadWidgetsIntent()) {
                        Image(systemName: "arrow.clockwise")
                            .font(.system(size: 11, weight: .semibold))
                    }
                    .buttonStyle(.plain)
                }
            }

            HStack(spacing: 8) {
                summaryChip(count: needsMe.count, title: WidgetFormatters.tr("Needs Me", "待处理", lang: lang), tone: needsMe.isEmpty ? "neutral" : "warn")
                summaryChip(count: running.count, title: WidgetFormatters.tr("Running", "运行中", lang: lang), tone: running.isEmpty ? "neutral" : "info")
                summaryChip(count: problems.count, title: WidgetFormatters.tr("Alerts", "告警", lang: lang), tone: problems.isEmpty ? "neutral" : "danger")
            }

            if !needsMe.isEmpty {
                ForEach(needsMe.prefix(2)) { item in
                    needsMeRow(item)
                }
            } else if !problems.isEmpty {
                ForEach(problems.prefix(2)) { prob in
                    problemRow(prob)
                }
            } else if !recent.isEmpty {
                ForEach(recent.prefix(2)) { run in
                    runRow(run)
                }
            } else {
                Text(WidgetFormatters.tr("No pending decisions or active alerts.", "当前暂无待处理审批或异常告警。", lang: lang))
                    .font(.system(size: 11.5))
                    .foregroundStyle(.secondary)
            }
            Spacer(minLength: 0)
        }
        .widgetURL(overviewURL)
    }

    private var largeView: some View {
        VStack(alignment: .leading, spacing: 8) {
            WidgetHeaderBar(
                title: WidgetFormatters.tr("Marklet Pulse", "运行态总览", lang: lang),
                subtitle: entry.workspaceTitle,
                systemImage: "waveform.path.ecg",
                isOnline: entry.data.isOnline,
                lang: lang
            ) {
                Button(intent: ReloadWidgetsIntent()) {
                    Image(systemName: "arrow.clockwise")
                        .font(.system(size: 11, weight: .semibold))
                }
                .buttonStyle(.plain)
            }

            HStack(spacing: 8) {
                summaryChip(count: needsMe.count, title: WidgetFormatters.tr("Needs Me", "待处理", lang: lang), tone: needsMe.isEmpty ? "neutral" : "warn")
                summaryChip(count: running.count, title: WidgetFormatters.tr("Running", "运行中", lang: lang), tone: running.isEmpty ? "neutral" : "info")
                summaryChip(count: problems.count, title: WidgetFormatters.tr("Problems", "异常", lang: lang), tone: problems.isEmpty ? "neutral" : "danger")
            }

            Divider().opacity(0.4)

            if !needsMe.isEmpty {
                sectionHeader(WidgetFormatters.tr("NEEDS ME", "待我处理", lang: lang))
                ForEach(needsMe.prefix(3)) { item in
                    needsMeRow(item)
                }
            }

            if !problems.isEmpty {
                sectionHeader(WidgetFormatters.tr("PROBLEMS", "异常告警", lang: lang))
                ForEach(problems.prefix(2)) { prob in
                    problemRow(prob)
                }
            }

            if !running.isEmpty {
                sectionHeader(WidgetFormatters.tr("RUNNING", "正在运行", lang: lang))
                ForEach(running.prefix(2)) { run in
                    runRow(run)
                }
            } else if !recent.isEmpty {
                sectionHeader(WidgetFormatters.tr("RECENT RUNS", "最近运行", lang: lang))
                ForEach(recent.prefix(needsMe.isEmpty && problems.isEmpty ? 5 : 2)) { run in
                    runRow(run)
                }
            }

            Spacer(minLength: 0)
        }
        .widgetURL(overviewURL)
    }

    private func sectionHeader(_ label: String) -> some View {
        Text(label)
            .font(.system(size: 9.5, weight: .bold))
            .foregroundStyle(.secondary)
            .tracking(0.5)
    }

    private func pulseCountCell(value: Int, label: String, tone: Color) -> some View {
        VStack(alignment: .leading, spacing: 1) {
            Text("\(value)")
                .font(.system(size: 20, weight: .bold, design: .rounded))
                .monospacedDigit()
                .foregroundStyle(value > 0 ? tone : .secondary)
            Text(label)
                .font(.system(size: 10))
                .foregroundStyle(.secondary)
                .lineLimit(1)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func summaryChip(count: Int, title: String, tone: String) -> some View {
        let style = MarkletToneStyle.resolve(tone)
        return HStack(spacing: 4) {
            Text("\(count)")
                .font(.system(size: 12, weight: .bold, design: .rounded))
                .monospacedDigit()
                .foregroundStyle(count > 0 ? style.color : .secondary)
            Text(title)
                .font(.system(size: 10.5))
                .foregroundStyle(.secondary)
                .lineLimit(1)
        }
        .padding(.horizontal, 7)
        .padding(.vertical, 4)
        .frame(maxWidth: .infinity)
        .background(
            RoundedRectangle(cornerRadius: 6, style: .continuous)
                .fill(Color.primary.opacity(0.06))
        )
    }

    @ViewBuilder
    private func needsMeRow(_ item: WidgetNeedsMeItem) -> some View {
        let rem = WidgetFormatters.deadlineRemaining(item.expiresAt, lang: lang)
        let rowContent = HStack(spacing: 6) {
            Image(systemName: item.kind == "approval" ? "shield.lefthalf.filled" : "square.and.pencil")
                .font(.system(size: 11))
                .foregroundStyle(Color.orange)
            VStack(alignment: .leading, spacing: 1) {
                Text(item.displayWorkflow)
                    .font(.system(size: 11.5, weight: .semibold))
                    .lineLimit(1)
                Text(item.subject)
                    .font(.system(size: 10))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            Spacer(minLength: 4)
            if !rem.label.isEmpty {
                WidgetPillBadge(text: rem.label, tone: rem.isUrgent ? "danger" : "warn")
            }
        }
        if let url = makeCardRowURL(item.deepLinkUrl) {
            Link(destination: url) { rowContent }
        } else {
            rowContent
        }
    }

    @ViewBuilder
    private func problemRow(_ prob: WidgetProblemItem) -> some View {
        let rowContent = HStack(spacing: 6) {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.system(size: 11))
                .foregroundStyle(Color.red)
            VStack(alignment: .leading, spacing: 1) {
                Text(prob.title)
                    .font(.system(size: 11.5, weight: .semibold))
                    .lineLimit(1)
                if let sub = prob.subtitle, !sub.isEmpty {
                    Text(sub)
                        .font(.system(size: 10))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
            }
            Spacer(minLength: 4)
            WidgetPillBadge(
                text: prob.kind == "service_crashed"
                    ? WidgetFormatters.tr("Service", "服务", lang: lang)
                    : WidgetFormatters.tr("Issue", "异常", lang: lang),
                tone: "danger"
            )
        }
        if let url = makeCardRowURL(prob.deepLinkUrl) {
            Link(destination: url) { rowContent }
        } else {
            rowContent
        }
    }

    @ViewBuilder
    private func runRow(_ run: WidgetRunItem) -> some View {
        let tone = run.status == "completed" ? "success" : (run.status == "running" ? "info" : "danger")
        let rowContent = HStack(spacing: 6) {
            Circle()
                .fill(MarkletToneStyle.resolve(tone).color)
                .frame(width: 6, height: 6)
            Text(run.displayWorkflow)
                .font(.system(size: 11.5, weight: .medium))
                .lineLimit(1)
            Spacer(minLength: 4)
            Text(WidgetFormatters.duration(run.latencyMs))
                .font(.system(size: 10, design: .monospaced))
                .foregroundStyle(.secondary)
        }
        if let url = makeCardRowURL(run.deepLinkUrl) {
            Link(destination: url) { rowContent }
        } else {
            rowContent
        }
    }
}

// MARK: - 2. Quick Runs

struct QuickRunsEntry: TimelineEntry {
    let date: Date
    let workspaceId: String
    let workspaceTitle: String?
    let data: LoadedWidgetSnapshot
}

struct QuickRunsProvider: AppIntentTimelineProvider {
    func placeholder(in context: Context) -> QuickRunsEntry {
        QuickRunsEntry(date: .now, workspaceId: "all", workspaceTitle: nil, data: .placeholder)
    }

    func snapshot(for configuration: QuickRunsConfigIntent, in context: Context) async -> QuickRunsEntry {
        if context.isPreview { return placeholder(in: context) }
        return await buildEntry(for: configuration)
    }

    func timeline(for configuration: QuickRunsConfigIntent, in context: Context) async -> Timeline<QuickRunsEntry> {
        let entry = await buildEntry(for: configuration)
        return Timeline(entries: [entry], policy: .after(Date().addingTimeInterval(entry.data.isOnline ? 300 : 900)))
    }

    private func buildEntry(for configuration: QuickRunsConfigIntent) async -> QuickRunsEntry {
        let loaded = await WidgetDataStore.loadSnapshot()
        let chosen = configuration.workspace?.id.trimmingCharacters(in: .whitespacesAndNewlines) ?? "all"
        let wsId = chosen.isEmpty ? "all" : chosen
        let wsTitle = wsId == "all" ? nil : (configuration.workspace?.name ?? wsId)
        return QuickRunsEntry(date: .now, workspaceId: wsId, workspaceTitle: wsTitle, data: loaded)
    }
}

struct MarkletQuickRunsWidget: Widget {
    let kind = "dev.marklet.widget.quickruns"

    var body: some WidgetConfiguration {
        AppIntentConfiguration(kind: kind, intent: QuickRunsConfigIntent.self, provider: QuickRunsProvider()) { entry in
            QuickRunsWidgetView(entry: entry)
                .containerBackground(.fill.tertiary, for: .widget)
        }
        .configurationDisplayName("Quick Runs")
        .description("Trigger pinned Marklet workflows in one click.")
        .supportedFamilies([.systemSmall, .systemMedium])
    }
}

private struct QuickRunsWidgetView: View {
    let entry: QuickRunsEntry
    @Environment(\.widgetFamily) private var family

    private var lang: String { entry.data.payload.language }

    private var presets: [WidgetQuickRunItem] {
        entry.data.payload.quickRuns.filter { entry.workspaceId == "all" || $0.workspaceId == entry.workspaceId }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            WidgetHeaderBar(
                title: WidgetFormatters.tr("Quick Runs", "快捷运行", lang: lang),
                subtitle: entry.workspaceTitle,
                systemImage: "bolt.fill",
                isOnline: entry.data.isOnline,
                lang: lang
            ) {
                EmptyView()
            }

            if presets.isEmpty {
                OfflineEmptyStateView(
                    title: WidgetFormatters.tr("No Pinned Presets", "暂无固定预设", lang: lang),
                    subtitle: WidgetFormatters.tr("Pin Quick-Run presets in Marklet to launch them here.", "在 Marklet 中固定常用预设后即可从此处一键运行。", lang: lang),
                    url: URL(string: "marklet://settings/customize")
                )
            } else {
                let limit = family == .systemSmall ? 2 : 4
                ForEach(presets.prefix(limit)) { preset in
                    presetRow(preset)
                }
                Spacer(minLength: 0)
            }
        }
        .widgetURL(URL(string: "marklet://overview"))
    }

    @ViewBuilder
    private func presetRow(_ preset: WidgetQuickRunItem) -> some View {
        let canDirect = entry.data.isOnline && preset.canDirectRun
        HStack(spacing: 6) {
            if let url = makeCardRowURL(preset.deepLinkUrl) {
                Link(destination: url) {
                    VStack(alignment: .leading, spacing: 1) {
                        Text(preset.title)
                            .font(.system(size: 11.5, weight: .semibold))
                            .lineLimit(1)
                        Text(preset.workflow)
                            .font(.system(size: 10))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }

            if canDirect {
                Button(intent: RunQuickPresetIntent(presetId: preset.id)) {
                    Image(systemName: "play.fill")
                        .font(.system(size: 10, weight: .semibold))
                        .padding(.horizontal, 8)
                        .padding(.vertical, 5)
                        .background(Capsule(style: .continuous).fill(Color.accentColor.opacity(0.18)))
                }
                .buttonStyle(.plain)
            } else if let url = makeCardRowURL(preset.deepLinkUrl) {
                Link(destination: url) {
                    Image(systemName: "arrow.up.forward.app")
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                }
            }
        }
        .padding(.vertical, 2)
    }
}

// MARK: - 3. Usage & Activity

struct UsageEntry: TimelineEntry {
    let date: Date
    let workspaceId: String
    let workspaceTitle: String?
    let rangeKey: String
    let data: LoadedWidgetSnapshot
}

struct UsageProvider: AppIntentTimelineProvider {
    func placeholder(in context: Context) -> UsageEntry {
        UsageEntry(date: .now, workspaceId: "all", workspaceTitle: nil, rangeKey: "7d", data: .placeholder)
    }

    func snapshot(for configuration: UsageConfigIntent, in context: Context) async -> UsageEntry {
        if context.isPreview { return placeholder(in: context) }
        return await buildEntry(for: configuration)
    }

    func timeline(for configuration: UsageConfigIntent, in context: Context) async -> Timeline<UsageEntry> {
        let entry = await buildEntry(for: configuration)
        return Timeline(entries: [entry], policy: .after(Date().addingTimeInterval(entry.data.isOnline ? 300 : 900)))
    }

    private func buildEntry(for configuration: UsageConfigIntent) async -> UsageEntry {
        let loaded = await WidgetDataStore.loadSnapshot()
        let chosen = configuration.workspace?.id.trimmingCharacters(in: .whitespacesAndNewlines) ?? "all"
        let wsId = chosen.isEmpty ? "all" : chosen
        let wsTitle = wsId == "all" ? nil : (configuration.workspace?.name ?? wsId)
        return UsageEntry(date: .now, workspaceId: wsId, workspaceTitle: wsTitle, rangeKey: configuration.range.rawValue, data: loaded)
    }
}

struct MarkletUsageWidget: Widget {
    let kind = "dev.marklet.widget.usage"

    var body: some WidgetConfiguration {
        AppIntentConfiguration(kind: kind, intent: UsageConfigIntent.self, provider: UsageProvider()) { entry in
            UsageWidgetView(entry: entry)
                .containerBackground(.fill.tertiary, for: .widget)
        }
        .configurationDisplayName("Usage & Activity")
        .description("Success rate, tokens, estimated cost, and run trend.")
        .supportedFamilies([.systemSmall, .systemMedium])
    }
}

private struct UsageWidgetView: View {
    let entry: UsageEntry
    @Environment(\.widgetFamily) private var family

    private var lang: String { entry.data.payload.language }

    private var slice: WidgetUsageSlice {
        entry.data.payload.usage["\(entry.workspaceId):\(entry.rangeKey)"]
            ?? entry.data.payload.usage["all:\(entry.rangeKey)"]
            ?? .empty
    }

    private var costText: String {
        if slice.estimatedCostUsd > 0 && slice.estimatedCostCny > 0 {
            return String(format: "$%.2f + ¥%.2f", slice.estimatedCostUsd, slice.estimatedCostCny)
        }
        if slice.estimatedCostCny > 0 {
            return String(format: "¥%.2f", slice.estimatedCostCny)
        }
        if slice.estimatedCostUsd > 0 {
            return String(format: "$%.2f", slice.estimatedCostUsd)
        }
        return "—"
    }

    private var overviewURL: URL? {
        if entry.workspaceId != "all" {
            return URL(string: "marklet://overview?workspace=\(entry.workspaceId.addingPercentEncoding(withAllowedCharacters: .urlQueryAllowed) ?? entry.workspaceId)")
        }
        return URL(string: "marklet://overview")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            WidgetHeaderBar(
                title: WidgetFormatters.tr("Usage (\(entry.rangeKey))", "统计 (\(entry.rangeKey))", lang: lang),
                subtitle: entry.workspaceTitle,
                systemImage: "chart.bar.fill",
                isOnline: entry.data.isOnline,
                lang: lang
            ) {
                EmptyView()
            }

            HStack(alignment: .firstTextBaseline, spacing: 10) {
                VStack(alignment: .leading, spacing: 1) {
                    Text(slice.successRatePct.map { "\($0)%" } ?? "—")
                        .font(.system(size: 22, weight: .bold, design: .rounded))
                        .monospacedDigit()
                    Text(WidgetFormatters.tr("\(slice.totalRuns) runs", "共 \(slice.totalRuns) 次", lang: lang))
                        .font(.system(size: 10))
                        .foregroundStyle(.secondary)
                }

                if family == .systemMedium {
                    Spacer(minLength: 4)
                    VStack(alignment: .trailing, spacing: 1) {
                        Text(WidgetFormatters.compactTokens(slice.totalTokens))
                            .font(.system(size: 15, weight: .semibold, design: .rounded))
                            .monospacedDigit()
                        Text(costText)
                            .font(.system(size: 10, design: .monospaced))
                            .foregroundStyle(.secondary)
                    }
                }
            }

            if !slice.daily.isEmpty {
                MiniBarSparkline(
                    values: slice.daily.map { Double($0.runs) },
                    color: .blue
                )
                .frame(height: family == .systemSmall ? 26 : 36)
            } else {
                Spacer(minLength: 0)
                Text(WidgetFormatters.tr("No runs recorded in range.", "当前周期内暂无运行记录。", lang: lang))
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
            }

            if family == .systemSmall && slice.totalTokens > 0 {
                HStack {
                    Text("\(WidgetFormatters.compactTokens(slice.totalTokens)) tok")
                        .font(.system(size: 10, design: .monospaced))
                        .foregroundStyle(.secondary)
                    Spacer()
                    Text(costText)
                        .font(.system(size: 10, design: .monospaced))
                        .foregroundStyle(.secondary)
                }
            }
        }
        .widgetURL(overviewURL)
    }
}
