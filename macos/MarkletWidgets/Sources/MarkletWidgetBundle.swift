import SwiftUI
import WidgetKit

@main
struct MarkletWidgetBundle: WidgetBundle {
    var body: some Widget {
        MarkletPulseWidget()
        MarkletQuickRunsWidget()
        MarkletUsageWidget()
        MarkletCustomCardWidget()
    }
}
