import Observation
import UIKit

/// Keeps the screen on while a page fills it (a dashboard on a stand): while
/// the device charges, unless the menu's Keep Screen On says otherwise.
@MainActor
@Observable
final class ScreenAwake {
    /// A page fills the screen, in front.
    var wanted = false { didSet { self.apply() } }
    /// The menu's choice, until the books close; `nil` follows the charger.
    private var chosen: Bool?
    private var charging = false
    @ObservationIgnored private var observer: (any NSObjectProtocol)?

    /// Whether the screen stays on for a page that fills it.
    var isOn: Bool {
        get { Self.staysOn(chosen: self.chosen, charging: self.charging) }
        set {
            self.chosen = newValue
            self.apply()
        }
    }

    nonisolated static func staysOn(chosen: Bool?, charging: Bool) -> Bool {
        chosen ?? charging
    }

    func start() {
        guard self.observer == nil else { return }
        UIDevice.current.isBatteryMonitoringEnabled = true
        self.readCharger()
        self.observer = NotificationCenter.default.addObserver(
            forName: UIDevice.batteryStateDidChangeNotification, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.readCharger() }
        }
    }

    /// The books are closing: the screen sleeps as usual again.
    func stop() {
        if let observer { NotificationCenter.default.removeObserver(observer) }
        self.observer = nil
        UIDevice.current.isBatteryMonitoringEnabled = false
        self.chosen = nil
        self.wanted = false
    }

    private func readCharger() {
        let state = UIDevice.current.batteryState
        self.charging = state == .charging || state == .full
        self.apply()
    }

    private func apply() {
        UIApplication.shared.isIdleTimerDisabled = self.wanted && self.isOn
    }
}
