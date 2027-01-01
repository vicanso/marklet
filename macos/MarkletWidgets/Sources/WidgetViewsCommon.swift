import AppIntents
import SwiftUI
import WidgetKit

struct MarkletToneStyle {
    let color: Color
    let tint: Color

    static func resolve(_ raw: String?) -> MarkletToneStyle {
        switch (raw ?? "neutral").lowercased() {
        case "info", "accent":
            return MarkletToneStyle(color: .blue, tint: Color.blue.opacity(0.14))
        case "success", "up", "ok":
            return MarkletToneStyle(color: .green, tint: Color.green.opacity(0.14))
        case "warn", "warning":
            return MarkletToneStyle(color: .orange, tint: Color.orange.opacity(0.14))
        case "danger", "error":
            return MarkletToneStyle(color: .red, tint: Color.red.opacity(0.14))
        default:
            return MarkletToneStyle(color: .secondary, tint: Color.primary.opacity(0.08))
        }
    }
}

struct WidgetPillBadge: View {
    let text: String
    let tone: String?
    @Environment(\.widgetRenderingMode) private var renderingMode

    var body: some View {
        let style = MarkletToneStyle.resolve(tone)
        Text(text)
            .font(.system(size: 10, weight: .semibold))
            .foregroundStyle(renderingMode == .fullColor ? style.color : .primary)
            .lineLimit(1)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(
                Capsule(style: .continuous)
                    .fill(renderingMode == .fullColor ? style.tint : Color.primary.opacity(0.12))
            )
    }
}

struct WidgetHeaderBar<Trailing: View>: View {
    let title: String
    let subtitle: String?
    let systemImage: String
    let isOnline: Bool
    let lang: String
    @ViewBuilder let trailing: () -> Trailing
    @Environment(\.widgetRenderingMode) private var renderingMode

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: systemImage)
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(renderingMode == .fullColor ? Color.accentColor : .primary)
                .widgetAccentable()

            VStack(alignment: .leading, spacing: 0) {
                Text(title)
                    .font(.system(size: 12.5, weight: .semibold))
                    .lineLimit(1)
                if let subtitle, !subtitle.isEmpty {
                    Text(subtitle)
                        .font(.system(size: 10))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
            }

            Spacer(minLength: 4)

            if !isOnline {
                WidgetPillBadge(
                    text: WidgetFormatters.tr("Offline", "离线", lang: lang),
                    tone: "neutral"
                )
            }

            trailing()
        }
    }
}

struct OfflineEmptyStateView: View {
    let title: String
    let subtitle: String
    let url: URL?

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Spacer(minLength: 0)
            Text(title)
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(.primary)
                .lineLimit(2)
            Text(subtitle)
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
                .lineLimit(3)
            Spacer(minLength: 0)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .widgetURL(url)
    }
}

struct MiniBarSparkline: View {
    let values: [Double]
    let color: Color
    @Environment(\.widgetRenderingMode) private var renderingMode

    var body: some View {
        GeometryReader { geo in
            let maxVal = max(values.max() ?? 1.0, 1.0)
            let count = values.count
            if count > 0 {
                let spacing: CGFloat = 2
                let barW = max(2, (geo.size.width - spacing * CGFloat(max(count - 1, 0))) / CGFloat(count))
                HStack(alignment: .bottom, spacing: spacing) {
                    ForEach(Array(values.enumerated()), id: \.offset) { idx, val in
                        let ratio = max(0.08, min(1.0, val / maxVal))
                        RoundedRectangle(cornerRadius: 1.5, style: .continuous)
                            .fill(renderingMode == .fullColor ? color.opacity(idx == count - 1 ? 0.95 : 0.45) : Color.primary.opacity(idx == count - 1 ? 0.9 : 0.4))
                            .frame(width: barW, height: max(2, geo.size.height * ratio))
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomLeading)
            }
        }
    }
}

func makeCardRowURL(_ raw: String?) -> URL? {
    WidgetFormatters.safeWidgetURL(raw)
}
