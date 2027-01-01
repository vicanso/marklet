import AppIntents
import SwiftUI
import WidgetKit

struct CustomCardEntry: TimelineEntry {
    let date: Date
    let selectedCompositeId: String?
    let data: LoadedWidgetSnapshot
}

struct CustomCardProvider: AppIntentTimelineProvider {
    func placeholder(in context: Context) -> CustomCardEntry {
        CustomCardEntry(date: .now, selectedCompositeId: "starter:my_todos", data: .placeholder)
    }

    func snapshot(for configuration: CustomCardConfigIntent, in context: Context) async -> CustomCardEntry {
        if context.isPreview {
            return placeholder(in: context)
        }
        let loaded = await WidgetDataStore.loadSnapshot()
        return CustomCardEntry(date: .now, selectedCompositeId: configuration.card?.id, data: loaded)
    }

    func timeline(for configuration: CustomCardConfigIntent, in context: Context) async -> Timeline<CustomCardEntry> {
        let loaded = await WidgetDataStore.loadSnapshot()
        let entry = CustomCardEntry(date: .now, selectedCompositeId: configuration.card?.id, data: loaded)
        let interval: TimeInterval = loaded.isOnline ? 300 : 900
        return Timeline(entries: [entry], policy: .after(Date().addingTimeInterval(interval)))
    }
}

struct MarkletCustomCardWidget: Widget {
    let kind = "dev.marklet.widget.custom"

    var body: some WidgetConfiguration {
        AppIntentConfiguration(kind: kind, intent: CustomCardConfigIntent.self, provider: CustomCardProvider()) { entry in
            CustomCardWidgetView(entry: entry)
                .containerBackground(.fill.tertiary, for: .widget)
        }
        .configurationDisplayName("Custom Card")
        .description("Display a workflow-published card (List, Metrics, Status, or Summary).")
        .supportedFamilies([.systemSmall, .systemMedium, .systemLarge])
    }
}

private struct CustomCardWidgetView: View {
    let entry: CustomCardEntry
    @Environment(\.widgetFamily) private var family

    private var lang: String { entry.data.payload.language }

    private var card: WidgetCardRecord? {
        let cards = entry.data.payload.customCards
        if let wanted = entry.selectedCompositeId,
           let matched = cards.first(where: { $0.compositeId == wanted }) {
            return matched
        }
        return cards.first
    }

    var body: some View {
        if let card {
            cardBody(card)
                .widgetURL(WidgetFormatters.safeWidgetURL(card.spec.url) ?? URL(string: "marklet://overview"))
        } else {
            OfflineEmptyStateView(
                title: WidgetFormatters.tr("Custom Card", "自定义业务卡片", lang: lang),
                subtitle: WidgetFormatters.tr(
                    "Publish a card via ctx.widgets.upsert() in any workflow, then pick it in Edit Widget.",
                    "在工作流或脚本中调用 ctx.widgets.upsert() 后，即可在此右键绑定对应卡片。",
                    lang: lang
                ),
                url: URL(string: "marklet://settings/customize")
            )
        }
    }

    @ViewBuilder
    private func cardBody(_ card: WidgetCardRecord) -> some View {
        let spec = card.spec
        let isStale = card.isStale(now: entry.date)
        VStack(alignment: .leading, spacing: 7) {
            WidgetHeaderBar(
                title: spec.title,
                subtitle: spec.subtitle ?? card.displayWorkspace,
                systemImage: templateSystemImage(spec.template),
                isOnline: entry.data.isOnline,
                lang: lang
            ) {
                HStack(spacing: 4) {
                    if isStale {
                        WidgetPillBadge(text: WidgetFormatters.tr("Stale", "陈旧", lang: lang), tone: "warn")
                    } else if let badge = spec.badge, !badge.isEmpty {
                        WidgetPillBadge(text: badge, tone: spec.tone)
                    }
                    if let _ = spec.refreshWorkflow, entry.data.isOnline {
                        Button(intent: RefreshCustomCardIntent(workspaceId: card.workspaceId, widgetId: card.widgetId)) {
                            Image(systemName: "arrow.clockwise")
                                .font(.system(size: 11, weight: .semibold))
                        }
                        .buttonStyle(.plain)
                    }
                }
            }

            switch spec.template.lowercased() {
            case "metrics":
                metricsTemplate(spec)
            case "status":
                statusTemplate(spec)
            case "text":
                textTemplate(spec)
            default:
                listTemplate(spec)
            }

            Spacer(minLength: 0)

            let footerLabel = spec.footer ?? WidgetFormatters.relativePast(card.updatedAt, lang: lang, now: entry.date)
            if !footerLabel.isEmpty {
                Text(footerLabel)
                    .font(.system(size: 9.5))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
        }
    }

    private func templateSystemImage(_ template: String) -> String {
        switch template.lowercased() {
        case "metrics": return "gauge.with.dots.needle.33percent"
        case "status": return "checkmark.shield"
        case "text": return "doc.text"
        default: return "checklist"
        }
    }

    @ViewBuilder
    private func listTemplate(_ spec: WidgetCardSpec) -> some View {
        let items = spec.items ?? []
        if items.isEmpty {
            Text(spec.emptyText ?? WidgetFormatters.tr("No items", "暂无条目", lang: lang))
                .font(.system(size: 11.5))
                .foregroundStyle(.secondary)
                .frame(maxWidth: .infinity, alignment: .leading)
        } else {
            let maxRows = family == .systemLarge ? 7 : (family == .systemMedium ? 3 : 2)
            ForEach(Array(items.prefix(maxRows).enumerated()), id: \.offset) { _, item in
                let rowView = HStack(spacing: 6) {
                    Circle()
                        .fill(MarkletToneStyle.resolve(item.tone).color)
                        .frame(width: 6, height: 6)
                    VStack(alignment: .leading, spacing: 0) {
                        Text(item.title)
                            .font(.system(size: 11.5, weight: .medium))
                            .lineLimit(1)
                        if family != .systemSmall, let sub = item.subtitle, !sub.isEmpty {
                            Text(sub)
                                .font(.system(size: 10))
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                        }
                    }
                    Spacer(minLength: 4)
                    if let badge = item.badge, !badge.isEmpty, family != .systemSmall {
                        WidgetPillBadge(text: badge, tone: item.tone)
                    } else if let trailing = item.trailing, !trailing.isEmpty {
                        Text(trailing)
                            .font(.system(size: 10, design: .monospaced))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                }
                if let url = makeCardRowURL(item.url) {
                    Link(destination: url) { rowView }
                } else {
                    rowView
                }
            }
        }
    }

    @ViewBuilder
    private func metricsTemplate(_ spec: WidgetCardSpec) -> some View {
        let metrics = spec.metrics ?? []
        if metrics.isEmpty {
            Text(spec.emptyText ?? WidgetFormatters.tr("No metrics", "暂无指标", lang: lang))
                .font(.system(size: 11.5))
                .foregroundStyle(.secondary)
        } else {
            let cols = family == .systemSmall ? 1 : (metrics.count >= 3 ? 3 : max(1, metrics.count))
            let limit = family == .systemSmall ? 2 : (family == .systemMedium ? 3 : 6)
            let visible = Array(metrics.prefix(limit))
            LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 8), count: cols), alignment: .leading, spacing: 8) {
                ForEach(visible) { metric in
                    let tile = VStack(alignment: .leading, spacing: 2) {
                        Text(metric.label)
                            .font(.system(size: 10))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                        Text(metric.value)
                            .font(.system(size: family == .systemSmall ? 16 : 18, weight: .bold, design: .rounded))
                            .monospacedDigit()
                            .foregroundStyle(MarkletToneStyle.resolve(metric.tone).color == .secondary ? .primary : MarkletToneStyle.resolve(metric.tone).color)
                            .lineLimit(1)
                        if let spark = metric.sparkline, !spark.isEmpty, family != .systemSmall {
                            MiniBarSparkline(values: spark, color: MarkletToneStyle.resolve(metric.tone).color)
                                .frame(height: 18)
                        } else if let delta = metric.delta, !delta.isEmpty {
                            Text(delta)
                                .font(.system(size: 10, design: .monospaced))
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    if let url = makeCardRowURL(metric.url) {
                        Link(destination: url) { tile }
                    } else {
                        tile
                    }
                }
            }
        }
    }

    @ViewBuilder
    private func statusTemplate(_ spec: WidgetCardSpec) -> some View {
        let statuses = spec.statuses ?? []
        if statuses.isEmpty {
            Text(spec.emptyText ?? WidgetFormatters.tr("No checks", "暂无状态项", lang: lang))
                .font(.system(size: 11.5))
                .foregroundStyle(.secondary)
        } else {
            let maxRows = family == .systemLarge ? 8 : (family == .systemMedium ? 4 : 3)
            ForEach(statuses.prefix(maxRows)) { st in
                let row = HStack(spacing: 6) {
                    Circle()
                        .fill(MarkletToneStyle.resolve(st.state).color)
                        .frame(width: 7, height: 7)
                    Text(st.label)
                        .font(.system(size: 11.5, weight: .medium))
                        .lineLimit(1)
                    Spacer(minLength: 4)
                    if let detail = st.detail, !detail.isEmpty, family != .systemSmall {
                        Text(detail)
                            .font(.system(size: 10))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                    if let checked = st.checkedAt, !checked.isEmpty {
                        Text(checked)
                            .font(.system(size: 10, design: .monospaced))
                            .foregroundStyle(.secondary)
                    }
                }
                if let url = makeCardRowURL(st.url) {
                    Link(destination: url) { row }
                } else {
                    row
                }
            }
        }
    }

    @ViewBuilder
    private func textTemplate(_ spec: WidgetCardSpec) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            if let headline = spec.headline ?? spec.summary, !headline.isEmpty {
                Text(headline)
                    .font(.system(size: 13, weight: .semibold))
                    .lineLimit(2)
            }
            if let bodyText = spec.body, !bodyText.isEmpty {
                Text(bodyText)
                    .font(.system(size: 11.5))
                    .foregroundStyle(.secondary)
                    .lineLimit(family == .systemLarge ? 8 : (family == .systemMedium ? 4 : 3))
            }
            if let bullets = spec.bullets, !bullets.isEmpty {
                let limit = family == .systemLarge ? 5 : (family == .systemMedium ? 2 : 1)
                ForEach(Array(bullets.prefix(limit).enumerated()), id: \.offset) { _, line in
                    Text("• \(line)")
                        .font(.system(size: 11))
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                }
            }
        }
    }
}
