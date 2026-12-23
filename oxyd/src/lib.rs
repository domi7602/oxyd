//! Oxyd-Clientbibliothek (`oxyd.dll`) fuer CEFs `bootstrap.exe` unter Windows.
//!
//! Auf Windows wird `bootstrap.exe` als `oxyd.exe` ausgeliefert. Es laedt
//! `oxyd.dll` aus demselben Verzeichnis und ruft in jedem Prozess (Browser
//! und alle Kindprozesse) `RunWinMain` auf.

pub mod shared;

/// Signatur laut CEF `include/cef_sandbox_win.h` (M138+):
/// `int RunWinMain(HINSTANCE, LPWSTR, int, void* sandbox_info, cef_version_info_t*)`.
///
/// # Safety
/// Darf nur von CEFs `bootstrap.exe` aufgerufen werden. `sandbox_info` muss
/// entweder null oder ein von `bootstrap.exe` erzeugtes `SandboxInterfaceInfo`
/// sein, das für die gesamte Dauer von `execute_process`/`initialize` gültig ist.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn RunWinMain(
    _instance: *mut std::ffi::c_void,
    _command_line: *mut u16,
    _command_show: i32,
    sandbox_info: *mut u8,
    _version_info: *mut std::ffi::c_void,
) -> i32 {
    // Supervisor fuer private Sitzungen bzw. Tor laeuft nur im uebergeordneten
    // Prozess (supervise() liest nur std::env::args_os() und ignoriert --type=).
    match shared::session::supervise() {
        Ok(Some(code)) => return code,
        Err(error) => {
            eprintln!("Oxyd: {error}");
            return 1;
        }
        Ok(None) => {}
    }

    shared::run_main(sandbox_info)
}
