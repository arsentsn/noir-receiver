//! What the phone's picker is told about this PC.

/// The PC's name as its owner knows it.
#[cfg(windows)]
pub fn computer_name() -> String {
    use windows::core::PWSTR;
    use windows::Win32::System::SystemInformation::{
        ComputerNamePhysicalDnsHostname, GetComputerNameExW,
    };
    // Not %COMPUTERNAME%, which is the NetBIOS form: upper case and cut to 15 characters.
    let mut buffer = [0u16; 256];
    let mut length = buffer.len() as u32;
    let got = unsafe {
        GetComputerNameExW(
            ComputerNamePhysicalDnsHostname,
            Some(PWSTR(buffer.as_mut_ptr())),
            &mut length,
        )
    };
    match got {
        Ok(()) if length > 0 => String::from_utf16_lossy(&buffer[..length as usize]),
        _ => "Windows PC".into(),
    }
}

/// `laptop` or `desktop`, by whether there is a battery: the one test that needs no model table.
#[cfg(windows)]
pub fn kind() -> &'static str {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    const NO_BATTERY: u8 = 128;
    const UNKNOWN: u8 = 255;
    let mut status = SYSTEM_POWER_STATUS::default();
    let known = unsafe { GetSystemPowerStatus(&mut status) }.is_ok();
    if known && status.BatteryFlag != UNKNOWN && status.BatteryFlag & NO_BATTERY == 0 {
        "laptop"
    } else {
        "desktop"
    }
}

#[cfg(not(windows))]
pub fn computer_name() -> String {
    "Noir Receiver test".into()
}

#[cfg(not(windows))]
pub fn kind() -> &'static str {
    "desktop"
}
