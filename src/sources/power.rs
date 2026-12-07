//! Battery and charger state, and which changes deserve a HUD.
//! Windows sends WM_POWERBROADCAST on every change; this decides which
//! ones matter (pure, so it's testable on a desktop with no battery).

use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

/// Battery levels that trigger a "Low battery" HUD when crossed on battery.
const LOW_LEVELS: [u8; 2] = [20, 10];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PowerState {
    pub has_battery: bool,
    /// Plugged in.
    pub ac: bool,
    /// 0..=100, or None if Windows doesn't know.
    pub percent: Option<u8>,
}

impl PowerState {
    pub fn from_status(s: &SYSTEM_POWER_STATUS) -> PowerState {
        // BatteryFlag 128 = no system battery, 255 = unknown status.
        let has_battery = s.BatteryFlag != 128 && s.BatteryFlag != 255;
        PowerState {
            has_battery,
            ac: s.ACLineStatus == 1,
            percent: (s.BatteryLifePercent <= 100).then_some(s.BatteryLifePercent),
        }
    }

    pub fn read() -> Option<PowerState> {
        let mut status = SYSTEM_POWER_STATUS::default();
        unsafe { GetSystemPowerStatus(&mut status) }.ok()?;
        Some(PowerState::from_status(&status))
    }
}

/// What a battery HUD should say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatteryEvent {
    pub percent: u8,
    pub charging: bool,
    pub low: bool,
}

/// The HUD to show for a change from `old` to `new`, if any:
/// plugging in or unplugging, or dropping past 20% / 10% on battery.
pub fn battery_event(old: PowerState, new: PowerState) -> Option<BatteryEvent> {
    if !new.has_battery {
        return None;
    }
    let percent = new.percent?;
    if old.ac != new.ac {
        return Some(BatteryEvent { percent, charging: new.ac, low: !new.ac && percent <= LOW_LEVELS[0] });
    }
    let crossed = old
        .percent
        .is_some_and(|before| LOW_LEVELS.iter().any(|&level| before > level && percent <= level));
    (!new.ac && crossed).then_some(BatteryEvent { percent, charging: false, low: true })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(ac: bool, percent: u8) -> PowerState {
        PowerState { has_battery: true, ac, percent: Some(percent) }
    }

    #[test]
    fn reads_win32_status() {
        let desktop = SYSTEM_POWER_STATUS { ACLineStatus: 1, BatteryFlag: 128, BatteryLifePercent: 255, ..Default::default() };
        assert_eq!(PowerState::from_status(&desktop), PowerState { has_battery: false, ac: true, percent: None });
        let laptop = SYSTEM_POWER_STATUS { ACLineStatus: 0, BatteryFlag: 1, BatteryLifePercent: 64, ..Default::default() };
        assert_eq!(PowerState::from_status(&laptop), state(false, 64));
    }

    #[test]
    fn plugging_in_and_unplugging() {
        assert_eq!(
            battery_event(state(false, 50), state(true, 50)),
            Some(BatteryEvent { percent: 50, charging: true, low: false })
        );
        assert_eq!(
            battery_event(state(true, 15), state(false, 15)),
            Some(BatteryEvent { percent: 15, charging: false, low: true })
        );
    }

    #[test]
    fn low_battery_only_when_crossing_on_battery() {
        assert_eq!(battery_event(state(false, 21), state(false, 20)).map(|e| e.low), Some(true));
        assert_eq!(battery_event(state(false, 11), state(false, 10)).map(|e| e.low), Some(true));
        // Already below: no repeat for every percent.
        assert_eq!(battery_event(state(false, 19), state(false, 18)), None);
        // Charging past it: nothing.
        assert_eq!(battery_event(state(true, 21), state(true, 20)), None);
        // Ordinary drain.
        assert_eq!(battery_event(state(false, 60), state(false, 59)), None);
    }

    #[test]
    fn desktops_never_show_battery_huds() {
        let desktop = PowerState { has_battery: false, ac: true, percent: None };
        assert_eq!(battery_event(desktop, PowerState { ac: false, ..desktop }), None);
    }
}
