//! Linux/X11-Feinheiten fuer den Agent-Betrieb.
//!
//! Wenn der Browser sichtbar auf einem echten Desktop laeuft, soll er dort
//! weder im Panel/Dock auftauchen noch den Fokus stehlen. Das sind
//! Window-Manager-Eigenschaften (EWMH), keine CEF-Sachen.

use cef::sys::cef_window_handle_t;

/// Setzt _NET_WM_STATE (skip taskbar/pager), _NET_WM_WINDOW_TYPE=UTILITY,
/// _NET_WM_USER_TIME=0 und WM_HINTS.input=False auf ein X11-Fenster.
#[cfg(feature = "linux-x11")]
pub fn set_no_dock_no_focus(window: cef_window_handle_t) {
    use std::ffi::CString;
    use x11_dl::xlib::*;

    if window == 0 {
        return;
    }

    // Chromium hat bereits eine X-Verbindung -- die nutzen wir mit, statt
    // eine zweite aufzumachen.
    let display = cef::get_xdisplay() as *mut Display;
    if display.is_null() {
        return;
    }
    let Ok(xlib) = Xlib::open() else {
        return;
    };

    let names = [
        "_NET_WM_STATE",
        "_NET_WM_STATE_SKIP_TASKBAR",
        "_NET_WM_STATE_SKIP_PAGER",
        "_NET_WM_WINDOW_TYPE",
        "_NET_WM_WINDOW_TYPE_UTILITY",
        "_NET_WM_USER_TIME",
    ];
    let Ok(names) = names
        .into_iter()
        .map(CString::new)
        .collect::<Result<Vec<_>, _>>()
    else {
        return;
    };
    let mut name_ptrs: Vec<*mut std::os::raw::c_char> =
        names.iter().map(|n| n.as_ptr() as *mut _).collect();
    let mut atoms = [0 as Atom; 6];
    unsafe {
        if (xlib.XInternAtoms)(
            display,
            name_ptrs.as_mut_ptr(),
            atoms.len() as i32,
            0,
            atoms.as_mut_ptr(),
        ) == 0
        {
            return;
        }

        // Nicht in Taskbar/Pager: _NET_WM_STATE = [SKIP_TASKBAR, SKIP_PAGER]
        let state = [atoms[1], atoms[2]];
        (xlib.XChangeProperty)(
            display,
            window,
            atoms[0],
            XA_ATOM,
            32,
            PropModeReplace as i32,
            state.as_ptr() as *const u8,
            state.len() as i32,
        );

        // Fenstertyp Utility: taucht in vielen WMs gar nicht erst im Dock auf.
        let window_type = [atoms[4]];
        (xlib.XChangeProperty)(
            display,
            window,
            atoms[3],
            XA_ATOM,
            32,
            PropModeReplace as i32,
            window_type.as_ptr() as *const u8,
            window_type.len() as i32,
        );

        // Kein Fokus-Klau beim Mappen (_NET_WM_USER_TIME = 0).
        let zero: std::os::raw::c_ulong = 0;
        (xlib.XChangeProperty)(
            display,
            window,
            atoms[5],
            XA_CARDINAL,
            32,
            PropModeReplace as i32,
            &zero as *const _ as *const u8,
            1,
        );

        // WM_HINTS.input = False: der WM gibt dem Fenster keinen Tastaturfokus.
        let mut hints: XWMHints = std::mem::zeroed();
        hints.flags = InputHint as std::os::raw::c_long;
        hints.input = 0;
        (xlib.XSetWMHints)(display, window, &mut hints);

        (xlib.XFlush)(display);
    }
}

/// Sucht Top-Level-Fenster, die zu unserem Prozess gehoeren, und markiert sie.
/// CEF gibt im Chrome-Style keinen brauchbaren Window-Handle her, deshalb
/// laufen wir ueber _NET_WM_PID.
#[cfg(feature = "linux-x11")]
pub fn apply_hints_to_process_windows(pid: u32) {
    use std::ffi::CString;
    use x11_dl::xlib::*;

    let display = cef::get_xdisplay() as *mut Display;
    if display.is_null() {
        return;
    }
    let Ok(xlib) = Xlib::open() else {
        return;
    };

    unsafe {
        let root = (xlib.XDefaultRootWindow)(display);
        let pid_name = CString::new("_NET_WM_PID").expect("static atom");
        let pid_atom = (xlib.XInternAtom)(display, pid_name.as_ptr(), 0);

        let mut root_ret: Window = 0;
        let mut parent_ret: Window = 0;
        let mut children: *mut Window = std::ptr::null_mut();
        let mut count: u32 = 0;
        if (xlib.XQueryTree)(
            display,
            root,
            &mut root_ret,
            &mut parent_ret,
            &mut children,
            &mut count,
        ) == 0
        {
            return;
        }

        let mut marked = 0;
        if !children.is_null() {
            for &window in std::slice::from_raw_parts(children, count as usize) {
                let mut actual_type: Atom = 0;
                let mut actual_format: std::os::raw::c_int = 0;
                let mut nitems: std::os::raw::c_ulong = 0;
                let mut bytes_after: std::os::raw::c_ulong = 0;
                let mut value: *mut u8 = std::ptr::null_mut();

                let status = (xlib.XGetWindowProperty)(
                    display,
                    window,
                    pid_atom,
                    0,
                    1,
                    0,
                    XA_CARDINAL,
                    &mut actual_type,
                    &mut actual_format,
                    &mut nitems,
                    &mut bytes_after,
                    &mut value,
                );
                if status == 0 && !value.is_null() {
                    if actual_format == 32
                        && nitems >= 1
                        && *(value as *const std::os::raw::c_ulong) == pid as std::os::raw::c_ulong
                    {
                        set_no_dock_no_focus(window);
                        marked += 1;
                    }
                    (xlib.XFree)(value as *mut _);
                }
            }
            (xlib.XFree)(children as *mut _);
        }

        if marked > 0 {
            println!(
                "window hints: {marked} Fenster fuer pid {pid} markiert (skip taskbar/pager, kein Fokus)"
            );
        }
    }
}

#[cfg(not(feature = "linux-x11"))]
pub fn set_no_dock_no_focus(_window: cef_window_handle_t) {}

#[cfg(not(feature = "linux-x11"))]
pub fn apply_hints_to_process_windows(_pid: u32) {}
