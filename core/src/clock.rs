//! Local wall-clock time for the clock/date display keys (no date crate needed).

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Local {
    pub year: i32,
    /// 1..=12
    pub month: u32,
    pub day: u32,
    /// 0 = Sunday
    pub weekday: u32,
    pub hour: u32,
    pub minute: u32,
}

#[cfg(unix)]
pub fn now() -> Local {
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        Local {
            year: tm.tm_year + 1900,
            month: tm.tm_mon as u32 + 1,
            day: tm.tm_mday as u32,
            weekday: tm.tm_wday as u32,
            hour: tm.tm_hour as u32,
            minute: tm.tm_min as u32,
        }
    }
}

#[cfg(windows)]
pub fn now() -> Local {
    let mut t: windows_sys::Win32::Foundation::SYSTEMTIME = unsafe { std::mem::zeroed() };
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
    Local {
        year: t.wYear as i32,
        month: t.wMonth as u32,
        day: t.wDay as u32,
        weekday: t.wDayOfWeek as u32,
        hour: t.wHour as u32,
        minute: t.wMinute as u32,
    }
}

const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// "14:05\nSat"
pub fn clock_text(t: Local) -> String {
    format!("{:02}:{:02}\n{}", t.hour, t.minute, DAYS[t.weekday as usize % 7])
}

/// "Dec 6\n2026"
pub fn date_text(t: Local) -> String {
    format!("{} {}\n{}", MONTHS[(t.month as usize + 11) % 12], t.day, t.year)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formats() {
        let t = Local { year: 2026, month: 12, day: 6, weekday: 0, hour: 9, minute: 5 };
        assert_eq!(clock_text(t), "09:05\nSun");
        assert_eq!(date_text(t), "Dec 6\n2026");
        let n = now();
        assert!((1..=12).contains(&n.month) && n.year >= 2024 && n.hour < 24);
    }
}
