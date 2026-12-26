use std::{cell::Cell, mem, ptr};

use ::windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::{
            Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute},
            Gdi::{InvalidateRect, MONITOR_DEFAULTTONULL, MonitorFromWindow, ValidateRect},
        },
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                GetClientRect, IsIconic, IsZoomed, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND,
                PBT_APMSUSPEND, SIZE_MAXIMIZED, SIZE_MINIMIZED, SIZE_RESTORED, SW_RESTORE,
                ShowWindow, WM_NCDESTROY, WM_PAINT, WM_POWERBROADCAST, WM_SIZE,
            },
        },
    },
    core::BOOL,
};
use iced_core::window::Id as WindowId;
use iced_runtime::{Task, window};

use crate::accessibility;

// Only the main HWND installs this subclass. Its callbacks run on its owner thread.
thread_local! {
    static LAST_VISIBLE: Cell<Option<(u32, i32, i32)>> = const { Cell::new(None) };
    static MINIMIZED: Cell<bool> = const { Cell::new(false) };
}

pub fn install<M: Send + 'static, A: Send + 'static>(
    id: WindowId,
    sender: accessibility::Sender<A>,
) -> Task<M> {
    with_hwnd(id, move |hwnd| {
        // The runtime owns this hidden window and runs this callback on its UI thread.
        unsafe {
            let mut rect = RECT::default();
            let kind = if IsZoomed(hwnd).as_bool() {
                SIZE_MAXIMIZED
            } else {
                SIZE_RESTORED
            };
            LAST_VISIBLE.set(
                GetClientRect(hwnd, &mut rect)
                    .ok()
                    .map(|()| (kind, rect.right, rect.bottom)),
            );
            MINIMIZED.set(false);
            if !SetWindowSubclass(hwnd, Some(window_proc), 0, 0).as_bool() {
                tracing::warn!("could not install the main window handler");
            }
            // Keep the HWND cloaked in DWM while ShowWindow/maximize and the first
            // DX12 swap-chain frame complete, preventing an unrendered black/white flash.
            set_cloaked(hwnd, true);
        }
        accessibility::install(hwnd, sender);
    })
}

pub fn uncloak<M: Send + 'static>(id: WindowId) -> Task<M> {
    with_hwnd(id, |hwnd| unsafe {
        set_cloaked(hwnd, false);
    })
}

pub fn restore<M: Send + 'static>(id: WindowId) -> Task<M> {
    with_hwnd(id, |hwnd| unsafe {
        set_cloaked(hwnd, false);
        // Let Windows restore the saved placement exactly once, including maximized windows.
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
    })
}

unsafe fn set_cloaked(hwnd: HWND, cloaked: bool) {
    let value = BOOL::from(cloaked);
    let _ = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_CLOAK,
            ptr::from_ref(&value).cast(),
            mem::size_of::<BOOL>() as u32,
        )
    };
}

pub fn is_on_monitor(id: WindowId) -> Task<bool> {
    window::run(id, |win| {
        if let Ok(handle) = win.window_handle()
            && let window::raw_window_handle::RawWindowHandle::Win32(raw) = handle.as_raw()
        {
            let hwnd = HWND(raw.hwnd.get() as _);
            return unsafe { !MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL).is_invalid() };
        }
        true
    })
}

fn with_hwnd<M: Send + 'static>(id: WindowId, f: impl FnOnce(HWND) + Send + 'static) -> Task<M> {
    window::run(id, move |win| {
        if let Ok(handle) = win.window_handle()
            && let window::raw_window_handle::RawWindowHandle::Win32(raw) = handle.as_raw()
        {
            f(HWND(raw.hwnd.get() as _));
        }
    })
    .discard()
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    subclass_id: usize,
    _: usize,
) -> LRESULT {
    match message {
        WM_POWERBROADCAST => match wparam.0 as u32 {
            PBT_APMSUSPEND => {
                tracing::info!("system suspending");
                crate::memory::power_event("suspend");
            }
            PBT_APMRESUMEAUTOMATIC => {
                tracing::info!("system resumed");
                crate::memory::power_event("resume");
            }
            PBT_APMRESUMESUSPEND => tracing::info!("user resumed session"),
            _ => {}
        },
        WM_SIZE if wparam.0 == SIZE_MINIMIZED as usize => {
            // Keep Iced's last drawable surface while Windows displays its thumbnail.
            MINIMIZED.set(true);
            return LRESULT(0);
        }
        WM_PAINT if MINIMIZED.get() => {
            // A hidden window can still receive redraw requests from the workbench.
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            return LRESULT(0);
        }
        WM_SIZE => {
            let width = i32::from(lparam.0 as u16);
            let height = i32::from((lparam.0 >> 16) as u16);
            let visible = Some((wparam.0 as u32, width, height));
            let previous = LAST_VISIBLE.replace(visible);
            if MINIMIZED.replace(false) && previous == visible {
                // Reconfiguring the same swap chain can expose a black frame to DWM.
                // Repaint any content that changed while minimized on the existing surface.
                let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
                return LRESULT(0);
            }
        }
        WM_NCDESTROY => {
            let _ = unsafe { RemoveWindowSubclass(hwnd, Some(window_proc), subclass_id) };
        }
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}
