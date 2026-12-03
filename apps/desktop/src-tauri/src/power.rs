//! Keep-awake and power status for the overnight review (docs/OVERNIGHT.md section 2.4).
//!
//! - [`KeepAwake`]: while it lives, the computer and its screen do not go to sleep on their own.
//!   Windows: `SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED |
//!   ES_DISPLAY_REQUIRED)` on the overnight job's own thread (the state belongs to that thread,
//!   so the guard is not `Send`), plus a power request (`PowerCreateRequest` with system,
//!   execution and display required). The screen is asked to stay on because on Modern Standby
//!   laptops (most 10th-generation business laptops) a screen that times out can put the whole
//!   machine into standby and suspend the app even while the system is asked to stay awake; the
//!   app dims its own window instead (the night screen). macOS: `/usr/bin/caffeinate -d -i -w
//!   <our pid>`, ended on drop (and by itself if the app dies). Elsewhere: not supported.
//! - [`power_status`]: on charger or battery, battery percent, free space on the case's disk,
//!   free memory, a pending Windows Update restart and Modern Standby.

use std::marker::PhantomData;
use std::path::Path;

use crate::types::PowerStatus;

/// Keeps the computer awake until dropped.
pub struct KeepAwake {
    #[cfg(target_os = "macos")]
    child: std::process::Child,
    /// The power request handle (null when Windows refused one; the thread state still holds).
    #[cfg(windows)]
    request: windows_sys::Win32::Foundation::HANDLE,
    /// Not `Send`: on Windows the request belongs to the thread that made it.
    _thread: PhantomData<*const ()>,
}

impl std::fmt::Debug for KeepAwake {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeepAwake")
    }
}

/// True when this platform can keep the computer awake.
pub fn keep_awake_supported() -> bool {
    cfg!(any(windows, target_os = "macos"))
}

impl KeepAwake {
    /// Asks the system not to sleep. `None` when it refused or this platform has no way.
    pub fn start() -> Option<KeepAwake> {
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Power::{
                ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
            };
            // SAFETY: plain Win32 call with flag constants; no pointers.
            let previous = unsafe {
                SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED)
            };
            if previous == 0 {
                return None;
            }
            Some(KeepAwake {
                request: power_request(),
                _thread: PhantomData,
            })
        }
        #[cfg(target_os = "macos")]
        {
            let child = std::process::Command::new("/usr/bin/caffeinate")
                .args(["-d", "-i", "-w", &std::process::id().to_string()])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .ok()?;
            Some(KeepAwake {
                child,
                _thread: PhantomData,
            })
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            None
        }
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            use windows_sys::Win32::Foundation::CloseHandle;
            use windows_sys::Win32::System::Power::{
                ES_CONTINUOUS, PowerClearRequest, PowerRequestDisplayRequired,
                PowerRequestExecutionRequired, PowerRequestSystemRequired, SetThreadExecutionState,
            };
            // SAFETY: as in `start`; ES_CONTINUOUS alone clears this thread's request.
            unsafe {
                SetThreadExecutionState(ES_CONTINUOUS);
            }
            if !self.request.is_null() {
                // SAFETY: `request` came from PowerCreateRequest and is closed once, here.
                unsafe {
                    for kind in [
                        PowerRequestSystemRequired,
                        PowerRequestExecutionRequired,
                        PowerRequestDisplayRequired,
                    ] {
                        PowerClearRequest(self.request, kind);
                    }
                    CloseHandle(self.request);
                }
            }
        }
        #[cfg(target_os = "macos")]
        {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// A power request that keeps the system, this process and the screen running (Windows 7 and
/// later). Null when Windows refused it; the thread execution state still holds then.
#[cfg(windows)]
fn power_request() -> windows_sys::Win32::Foundation::HANDLE {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Power::{
        PowerCreateRequest, PowerRequestDisplayRequired, PowerRequestExecutionRequired,
        PowerRequestSystemRequired, PowerSetRequest,
    };
    use windows_sys::Win32::System::Threading::{
        POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
    };
    let mut reason: Vec<u16> = "Evidence Vault is preparing your case overnight"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let context = REASON_CONTEXT {
        Version: 0, // POWER_REQUEST_CONTEXT_VERSION
        Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
        Reason: REASON_CONTEXT_0 {
            SimpleReasonString: reason.as_mut_ptr(),
        },
    };
    // SAFETY: `context` and the NUL-terminated `reason` it points to live across the call.
    let handle = unsafe { PowerCreateRequest(&context) };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return std::ptr::null_mut();
    }
    for kind in [
        PowerRequestSystemRequired,
        PowerRequestExecutionRequired,
        PowerRequestDisplayRequired,
    ] {
        // SAFETY: `handle` is a live power request; a refused kind is simply not held.
        unsafe {
            PowerSetRequest(handle, kind);
        }
    }
    handle
}

/// On charger or battery, battery level and free space on the disk holding `dir`, free
/// memory, a pending Windows Update restart and Modern Standby.
pub fn power_status(dir: Option<&Path>) -> PowerStatus {
    let (on_ac_power, battery_percent) = battery();
    PowerStatus {
        on_ac_power,
        battery_percent,
        free_disk_bytes: dir.and_then(free_disk_bytes),
        keep_awake_supported: keep_awake_supported(),
        models_free_disk_bytes: None,
        available_memory_bytes: available_memory(),
        restart_pending: restart_pending(),
        modern_standby: modern_standby(),
    }
}

/// Free space on the disk holding `dir` (`None` when it cannot be read).
pub fn free_space(dir: &Path) -> Option<u64> {
    // The folder may not exist yet (the models folder before the first download): ask about
    // the nearest folder that does.
    let mut d = Some(dir);
    while let Some(p) = d {
        if p.exists() {
            return free_disk_bytes(p);
        }
        d = p.parent();
    }
    None
}

/// Physical memory free right now (Windows).
#[cfg(windows)]
fn available_memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: an all-zero MEMORYSTATUSEX is valid; dwLength is set before the call.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: `status` is a valid, writable MEMORYSTATUSEX with its length set.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    (ok != 0).then_some(status.ullAvailPhys)
}

#[cfg(not(windows))]
fn available_memory() -> Option<u64> {
    None
}

/// True when Windows Update (or a servicing step) waits for a restart. Windows restarts for
/// updates outside active hours, which means at night, and a restart ends the review.
#[cfg(windows)]
fn restart_pending() -> Option<bool> {
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, RegCloseKey, RegOpenKeyExW,
    };
    let exists = |path: &str| -> bool {
        let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: `wide` is NUL-terminated and `key` is a valid out pointer.
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                wide.as_ptr(),
                0,
                KEY_READ | KEY_WOW64_64KEY,
                &mut key,
            )
        };
        if status == 0 {
            // SAFETY: `key` was opened just above.
            unsafe {
                RegCloseKey(key);
            }
            true
        } else {
            false
        }
    };
    Some(
        exists(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired",
        ) || exists(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootPending",
        ),
    )
}

#[cfg(not(windows))]
fn restart_pending() -> Option<bool> {
    None
}

/// True when this laptop uses Modern Standby (S0 low-power idle).
#[cfg(windows)]
fn modern_standby() -> Option<bool> {
    use windows_sys::Win32::System::Power::{
        CallNtPowerInformation, SYSTEM_POWER_CAPABILITIES, SystemPowerCapabilities,
    };
    // SAFETY: an all-zero SYSTEM_POWER_CAPABILITIES is valid (plain integers and bools).
    let mut caps: SYSTEM_POWER_CAPABILITIES = unsafe { std::mem::zeroed() };
    // SAFETY: the output buffer is `caps`, writable and of the size passed.
    let status = unsafe {
        CallNtPowerInformation(
            SystemPowerCapabilities,
            std::ptr::null(),
            0,
            (&mut caps as *mut SYSTEM_POWER_CAPABILITIES).cast(),
            std::mem::size_of::<SYSTEM_POWER_CAPABILITIES>() as u32,
        )
    };
    (status == 0).then_some(caps.AoAc)
}

#[cfg(not(windows))]
fn modern_standby() -> Option<bool> {
    None
}

#[cfg(windows)]
fn battery() -> (Option<bool>, Option<u32>) {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut s = SYSTEM_POWER_STATUS {
        ACLineStatus: 255,
        BatteryFlag: 255,
        BatteryLifePercent: 255,
        SystemStatusFlag: 0,
        BatteryLifeTime: 0,
        BatteryFullLifeTime: 0,
    };
    // SAFETY: `s` is a valid, writable SYSTEM_POWER_STATUS.
    if unsafe { GetSystemPowerStatus(&mut s) } == 0 {
        return (None, None);
    }
    // BatteryFlag 128: no system battery (a desktop PC): always on mains power.
    if s.BatteryFlag == 128 {
        return (Some(true), None);
    }
    let ac = match s.ACLineStatus {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    };
    let percent = (s.BatteryLifePercent <= 100).then_some(u32::from(s.BatteryLifePercent));
    (ac, percent)
}

#[cfg(target_os = "macos")]
fn battery() -> (Option<bool>, Option<u32>) {
    match std::process::Command::new("/usr/bin/pmset")
        .args(["-g", "ps"])
        .output()
    {
        Ok(out) if out.status.success() => parse_pmset(&String::from_utf8_lossy(&out.stdout)),
        _ => (None, None),
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn battery() -> (Option<bool>, Option<u32>) {
    (None, None)
}

/// Reads `pmset -g ps`: "Now drawing from 'AC Power'" / "'Battery Power'" and the first "NN%".
/// A Mac without a battery draws from AC Power and lists no percent.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn parse_pmset(text: &str) -> (Option<bool>, Option<u32>) {
    let ac = if text.contains("'AC Power'") {
        Some(true)
    } else if text.contains("'Battery Power'") {
        Some(false)
    } else {
        None
    };
    let percent = text.lines().skip(1).find_map(|line| {
        let i = line.find('%')?;
        let digits: String = line[..i]
            .chars()
            .rev()
            .take_while(char::is_ascii_digit)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        digits.parse::<u32>().ok().filter(|p| *p <= 100)
    });
    (ac, percent)
}

#[cfg(windows)]
fn free_disk_bytes(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0u64;
    // SAFETY: `wide` is NUL-terminated; the out pointers are valid or null.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free)
}

#[cfg(not(windows))]
fn free_disk_bytes(dir: &Path) -> Option<u64> {
    // POSIX `df -Pk`: the fourth column of the second line is the space free, in KiB.
    let out = std::process::Command::new("/bin/df")
        .arg("-Pk")
        .arg(dir)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_df(&String::from_utf8_lossy(&out.stdout))
}

#[cfg_attr(windows, allow(dead_code))]
pub(crate) fn parse_df(text: &str) -> Option<u64> {
    let line = text.lines().nth(1)?;
    let kib: u64 = line.split_whitespace().nth(3)?.parse().ok()?;
    Some(kib.saturating_mul(1024))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pmset_and_df_are_read() {
        let laptop = "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=1234)\t18%; discharging; 1:02 remaining present: true\n";
        assert_eq!(parse_pmset(laptop), (Some(false), Some(18)));
        let charging = "Now drawing from 'AC Power'\n -InternalBattery-0 (id=99)\t100%; charged; 0:00 remaining present: true\n";
        assert_eq!(parse_pmset(charging), (Some(true), Some(100)));
        assert_eq!(
            parse_pmset("Now drawing from 'AC Power'\n"),
            (Some(true), None)
        );
        let df = "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/disk3s5 971350180 900000000 48236892 95% /System/Volumes/Data\n";
        assert_eq!(parse_df(df), Some(48_236_892 * 1024));
    }

    #[test]
    fn status_on_this_computer() {
        let tmp = tempfile::tempdir().expect("tmp");
        let s = power_status(Some(tmp.path()));
        assert!(s.free_disk_bytes.is_some_and(|b| b > 0));
        let awake = KeepAwake::start();
        assert_eq!(awake.is_some(), keep_awake_supported());
        drop(awake);
    }
}
