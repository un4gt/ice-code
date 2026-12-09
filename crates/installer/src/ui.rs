use std::{
    cell::RefCell,
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr,
    rc::Rc,
};

use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Globalization::GetUserDefaultUILanguage,
        Graphics::Gdi::{
            BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush,
            DEFAULT_CHARSET, DeleteObject, EndPaint, FillRect, GetMonitorInfoW, HBRUSH, HDC, HFONT,
            HGDIOBJ, InvalidateRect, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
            OUT_DEFAULT_PRECIS, PAINTSTRUCT, SetBkMode, SetTextColor, TRANSPARENT,
        },
        Storage::FileSystem::GetDiskFreeSpaceExW,
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
                CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
            },
            LibraryLoader::GetModuleHandleW,
        },
        UI::{
            Controls::{ICC_STANDARD_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx},
            HiDpi::{
                AdjustWindowRectExForDpi, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
                GetDpiForWindow, SetProcessDpiAwarenessContext,
            },
            Input::KeyboardAndMouse::{EnableWindow, SetFocus},
            Shell::{
                FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog,
                IFileOpenDialog, IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
            },
            WindowsAndMessaging::{
                BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT,
                CreateWindowExW, DI_NORMAL, DefWindowProcW, DestroyIcon, DestroyWindow,
                DispatchMessageW, DrawIconEx, EN_CHANGE, ES_AUTOHSCROLL, ES_LEFT, GWLP_USERDATA,
                GetClientRect, GetDlgCtrlID, GetMessageW, GetWindowLongPtrW, GetWindowTextLengthW,
                GetWindowTextW, HICON, HMENU, IDC_ARROW, IDCANCEL, IDOK, IMAGE_ICON,
                IsDialogMessageW, LR_DEFAULTCOLOR, LR_SHARED, LoadCursorW, LoadImageW,
                MB_ICONERROR, MB_OK, MSG, MessageBoxW, PostQuitMessage, RegisterClassExW, SW_SHOW,
                SendMessageW, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
                TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_COMMAND,
                WM_CTLCOLORSTATIC, WM_DESTROY, WM_NCDESTROY, WM_PAINT, WM_SETFONT, WNDCLASSEXW,
                WS_CAPTION, WS_CHILD, WS_EX_CLIENTEDGE, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP,
                WS_VISIBLE,
            },
        },
    },
    core::{PCWSTR, PWSTR},
};

use crate::path::{self, ValidationError};

const ICON_RESOURCE_ID: u16 = 1;
const STATIC_LEFT_NOPREFIX: u32 = 0x0000_0080; // SS_LEFT (0x0) | SS_NOPREFIX (0x80)
const ID_INSTALL_BTN: i32 = IDOK.0;
const ID_CANCEL_BTN: i32 = IDCANCEL.0;
const ID_PATH_EDIT: i32 = 101;
const ID_BROWSE_BTN: i32 = 102;
const ID_STATUS_TEXT: i32 = 103;
const ID_FOOTER_NOTE: i32 = 104;
const ID_RESET_BTN: i32 = 105;
const ID_SUBTITLE_TEXT: i32 = 106;

const LOGICAL_WIDTH: i32 = 560;
const LOGICAL_HEIGHT: i32 = 286;
const FOOTER_TOP: i32 = 226;

const COLOR_BG: COLORREF = COLORREF(0x00FF_FFFF);
const COLOR_FOOTER_BG: COLORREF = COLORREF(0x00F8_F5F3);
const COLOR_DIVIDER: COLORREF = COLORREF(0x00EB_E5E1);
const COLOR_TITLE: COLORREF = COLORREF(0x0024_1E1A);
const COLOR_MUTED: COLORREF = COLORREF(0x0072_645A);
const COLOR_OK: COLORREF = COLORREF(0x004E_6B2E);
const COLOR_ERROR: COLORREF = COLORREF(0x0028_28C6);

#[derive(Clone, Copy)]
struct Strings {
    zh: bool,
    window_title: &'static str,
    subtitle_default: &'static str,
    path_label: &'static str,
    browse: &'static str,
    browse_title: &'static str,
    reset: &'static str,
    cancel: &'static str,
    install: &'static str,
    footer_note: &'static str,
    upgrade_hint: &'static str,
    err_empty: &'static str,
    err_not_absolute: &'static str,
    err_drive_root: &'static str,
    err_protected: &'static str,
    err_existing_file: &'static str,
    err_non_empty: &'static str,
    err_drive_unavailable: &'static str,
    err_not_writable: &'static str,
}

impl Strings {
    fn current() -> Self {
        // Primary language ID 0x04 is Chinese (Simplified & Traditional).
        let lang_id = unsafe { GetUserDefaultUILanguage() };
        let zh = (lang_id & 0x03FF) == 0x04;
        if zh {
            Self {
                zh: true,
                window_title: "Ice Code 安装程序",
                subtitle_default: "请选择安装位置",
                path_label: "安装目录",
                browse: "浏览...",
                browse_title: "选择 Ice Code 安装目录",
                reset: "恢复默认",
                cancel: "取消",
                install: "安装",
                footer_note: "当前用户安装 · 支持应用内自动更新",
                upgrade_hint: "将覆盖升级此目录中现有的 Ice Code 安装",
                err_empty: "请输入或选择安装目录。",
                err_not_absolute: "请输入完整的绝对路径（例如 D:\\Apps\\IceCode）。",
                err_drive_root: "不能直接安装到磁盘根目录，请选择或新建子目录。",
                err_protected: "不能直接安装到系统或用户根目录，请指定专用子目录（如 ...\\IceCode）。",
                err_existing_file: "目标路径已存在同名文件，请更换目录。",
                err_non_empty: "该目录非空且不是现有 Ice Code 安装目录，请选择空目录或新建子目录（如 ...\\IceCode）。",
                err_drive_unavailable: "目标磁盘驱动器不存在或不可访问，请检查路径。",
                err_not_writable: "当前用户对该目录没有写入权限，请选择用户可写目录以支持自动更新。",
            }
        } else {
            Self {
                zh: false,
                window_title: "Ice Code Setup",
                subtitle_default: "Choose installation location",
                path_label: "Install location",
                browse: "Browse...",
                browse_title: "Select Ice Code installation folder",
                reset: "Default",
                cancel: "Cancel",
                install: "Install",
                footer_note: "Per-user install · supports auto-updates",
                upgrade_hint: "Will upgrade the existing Ice Code installation in this folder",
                err_empty: "Enter or browse for an installation folder.",
                err_not_absolute: "Enter an absolute path (for example, D:\\Apps\\IceCode).",
                err_drive_root: "Cannot install directly to a drive root. Choose or create a subfolder.",
                err_protected: "Cannot install directly into a system or profile root. Use a dedicated subfolder.",
                err_existing_file: "A file already exists at that path. Choose another folder.",
                err_non_empty: "That folder is not empty and is not an existing Ice Code install. Choose an empty folder or subfolder.",
                err_drive_unavailable: "The target drive does not exist or is unavailable.",
                err_not_writable: "You do not have write permission for this folder. Choose a writable folder for auto-updates.",
            }
        }
    }

    fn subtitle(&self, version: &str) -> String {
        if version.is_empty() {
            self.subtitle_default.to_owned()
        } else if self.zh {
            format!("版本 {version} · {}", self.subtitle_default)
        } else {
            format!("Version {version} · {}", self.subtitle_default)
        }
    }

    fn fresh_hint(&self, free_bytes: Option<u64>) -> String {
        match free_bytes {
            Some(bytes) => {
                let space = format_bytes(bytes);
                if self.zh {
                    format!("将安装到此目录（可用空间 {space}）")
                } else {
                    format!("Will install to this folder ({space} available)")
                }
            }
            None => {
                if self.zh {
                    "将安装到此目录".to_owned()
                } else {
                    "Will install to this folder".to_owned()
                }
            }
        }
    }

    fn error(&self, error: ValidationError) -> &'static str {
        match error {
            ValidationError::Empty => self.err_empty,
            ValidationError::NotAbsolute => self.err_not_absolute,
            ValidationError::DriveRoot => self.err_drive_root,
            ValidationError::ProtectedDirectory => self.err_protected,
            ValidationError::ExistingFile => self.err_existing_file,
            ValidationError::NonEmptyUnrelated => self.err_non_empty,
            ValidationError::DriveUnavailable => self.err_drive_unavailable,
            ValidationError::NotWritable => self.err_not_writable,
        }
    }
}

struct DialogState {
    strings: Strings,
    default_dir: PathBuf,
    protected: Vec<PathBuf>,
    dpi: u32,
    edit_hwnd: HWND,
    status_hwnd: HWND,
    install_hwnd: HWND,
    reset_hwnd: HWND,
    title_font: HFONT,
    body_font: HFONT,
    small_font: HFONT,
    bg_brush: HBRUSH,
    footer_brush: HBRUSH,
    divider_brush: HBRUSH,
    large_icon: HICON,
    status_error: bool,
    chosen: Rc<RefCell<Option<PathBuf>>>,
}

impl Drop for DialogState {
    fn drop(&mut self) {
        unsafe {
            for font in [self.title_font, self.body_font, self.small_font] {
                if !font.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(font.0));
                }
            }
            for brush in [self.bg_brush, self.footer_brush, self.divider_brush] {
                if !brush.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(brush.0));
                }
            }
            if !self.large_icon.is_invalid() {
                let _ = DestroyIcon(self.large_icon);
            }
        }
    }
}

pub(crate) fn show_error_box(message: &str) {
    let strings = Strings::current();
    let title = wide_null(strings.window_title);
    let body = wide_null(message);
    unsafe {
        let _ = MessageBoxW(
            None,
            PCWSTR(body.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

pub(crate) fn prompt_install_directory(
    version: &str,
    default_dir: PathBuf,
) -> Result<Option<PathBuf>, String> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let icc = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES,
        };
        let _ = InitCommonControlsEx(&icc);
    }

    let strings = Strings::current();
    let hinstance = unsafe { GetModuleHandleW(None).map_err(|e| e.to_string())? };
    let class_name = wide_null("IceCodeSetupWindow");

    let small_icon = unsafe {
        LoadImageW(
            Some(hinstance.into()),
            PCWSTR(usize::from(ICON_RESOURCE_ID) as *const u16),
            IMAGE_ICON,
            0,
            0,
            LR_DEFAULTCOLOR | LR_SHARED,
        )
        .ok()
        .map(|handle| HICON(handle.0))
        .unwrap_or_default()
    };
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };
    let bg_brush = unsafe { CreateSolidBrush(COLOR_BG) };
    let footer_brush = unsafe { CreateSolidBrush(COLOR_FOOTER_BG) };
    let divider_brush = unsafe { CreateSolidBrush(COLOR_DIVIDER) };

    let wnd_class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(window_proc),
        hInstance: hinstance.into(),
        hIcon: small_icon,
        hIconSm: small_icon,
        hCursor: cursor,
        hbrBackground: bg_brush,
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    let atom = unsafe { RegisterClassExW(&wnd_class) };
    if atom == 0 {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(bg_brush.0));
            let _ = DeleteObject(HGDIOBJ(footer_brush.0));
            let _ = DeleteObject(HGDIOBJ(divider_brush.0));
        }
        return Err("Failed to register installer window class".to_owned());
    }

    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
    let title_w = wide_null(strings.window_title);
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            LOGICAL_WIDTH,
            LOGICAL_HEIGHT,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
        .map_err(|e| e.to_string())?
    };

    let dpi = unsafe {
        let value = GetDpiForWindow(hwnd);
        if value == 0 { 96 } else { value }
    };

    let mut rect = RECT {
        left: 0,
        top: 0,
        right: scale(LOGICAL_WIDTH, dpi),
        bottom: scale(LOGICAL_HEIGHT, dpi),
    };
    unsafe {
        let _ = AdjustWindowRectExForDpi(&mut rect, style, false, WINDOW_EX_STYLE(0), dpi);
    }
    let win_w = rect.right - rect.left;
    let win_h = rect.bottom - rect.top;
    let (x, y) = center_on_primary_monitor(win_w, win_h);
    unsafe {
        let _ = SetWindowPos(hwnd, None, x, y, win_w, win_h, Default::default());
    }

    let font_face = if strings.zh {
        "Microsoft YaHei UI"
    } else {
        "Segoe UI"
    };
    let title_font = create_font(font_face, -scale(20, dpi), 600);
    let body_font = create_font(font_face, -scale(14, dpi), 400);
    let small_font = create_font(font_face, -scale(12, dpi), 400);
    let large_icon = unsafe {
        LoadImageW(
            Some(hinstance.into()),
            PCWSTR(usize::from(ICON_RESOURCE_ID) as *const u16),
            IMAGE_ICON,
            scale(42, dpi),
            scale(42, dpi),
            LR_DEFAULTCOLOR,
        )
        .ok()
        .map(|handle| HICON(handle.0))
        .unwrap_or_default()
    };

    let pad = scale(24, dpi);
    let content_w = scale(LOGICAL_WIDTH, dpi) - pad * 2;
    let header_text_x = pad + scale(54, dpi);

    let title_lbl = create_child(
        hwnd,
        hinstance.into(),
        "STATIC",
        "Ice Code",
        WS_CHILD | WS_VISIBLE | WINDOW_STYLE(STATIC_LEFT_NOPREFIX),
        WINDOW_EX_STYLE(0),
        header_text_x,
        scale(20, dpi),
        content_w - scale(54, dpi),
        scale(26, dpi),
        0,
        title_font,
    );
    let _ = title_lbl;

    let subtitle_text = strings.subtitle(version);
    let _subtitle_lbl = create_child(
        hwnd,
        hinstance.into(),
        "STATIC",
        &subtitle_text,
        WS_CHILD | WS_VISIBLE | WINDOW_STYLE(STATIC_LEFT_NOPREFIX),
        WINDOW_EX_STYLE(0),
        header_text_x,
        scale(48, dpi),
        content_w - scale(54, dpi),
        scale(20, dpi),
        ID_SUBTITLE_TEXT,
        small_font,
    );

    let _path_lbl = create_child(
        hwnd,
        hinstance.into(),
        "STATIC",
        strings.path_label,
        WS_CHILD | WS_VISIBLE | WINDOW_STYLE(STATIC_LEFT_NOPREFIX),
        WINDOW_EX_STYLE(0),
        pad,
        scale(92, dpi),
        content_w,
        scale(20, dpi),
        0,
        body_font,
    );

    let browse_w = scale(92, dpi);
    let gap = scale(8, dpi);
    let edit_w = content_w - browse_w - gap;
    let row_h = scale(30, dpi);
    let row_y = scale(116, dpi);
    let default_text = default_dir.to_string_lossy().into_owned();

    let edit_hwnd = create_child(
        hwnd,
        hinstance.into(),
        "EDIT",
        &default_text,
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE((ES_LEFT | ES_AUTOHSCROLL) as u32),
        WS_EX_CLIENTEDGE,
        pad,
        row_y,
        edit_w,
        row_h,
        ID_PATH_EDIT,
        body_font,
    );

    let _browse_hwnd = create_child(
        hwnd,
        hinstance.into(),
        "BUTTON",
        strings.browse,
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        pad + edit_w + gap,
        row_y,
        browse_w,
        row_h,
        ID_BROWSE_BTN,
        body_font,
    );

    let status_hwnd = create_child(
        hwnd,
        hinstance.into(),
        "STATIC",
        "",
        WS_CHILD | WS_VISIBLE | WINDOW_STYLE(STATIC_LEFT_NOPREFIX),
        WINDOW_EX_STYLE(0),
        pad,
        scale(156, dpi),
        content_w,
        scale(56, dpi),
        ID_STATUS_TEXT,
        small_font,
    );

    let footer_y = scale(FOOTER_TOP, dpi);
    let btn_h = scale(30, dpi);
    let btn_y = footer_y + (scale(LOGICAL_HEIGHT - FOOTER_TOP, dpi) - btn_h) / 2;
    let install_w = scale(88, dpi);
    let cancel_w = scale(80, dpi);
    let reset_w = scale(88, dpi);
    let right_edge = scale(LOGICAL_WIDTH, dpi) - pad;

    let install_x = right_edge - install_w;
    let cancel_x = install_x - gap - cancel_w;
    let reset_x = cancel_x - gap - reset_w;

    let _footer_note = create_child(
        hwnd,
        hinstance.into(),
        "STATIC",
        strings.footer_note,
        WS_CHILD | WS_VISIBLE | WINDOW_STYLE(STATIC_LEFT_NOPREFIX),
        WINDOW_EX_STYLE(0),
        pad,
        btn_y + scale(6, dpi),
        reset_x - pad - gap,
        scale(20, dpi),
        ID_FOOTER_NOTE,
        small_font,
    );

    let reset_hwnd = create_child(
        hwnd,
        hinstance.into(),
        "BUTTON",
        strings.reset,
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        reset_x,
        btn_y,
        reset_w,
        btn_h,
        ID_RESET_BTN,
        body_font,
    );

    let _cancel_hwnd = create_child(
        hwnd,
        hinstance.into(),
        "BUTTON",
        strings.cancel,
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        cancel_x,
        btn_y,
        cancel_w,
        btn_h,
        ID_CANCEL_BTN,
        body_font,
    );

    let install_hwnd = create_child(
        hwnd,
        hinstance.into(),
        "BUTTON",
        strings.install,
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
        WINDOW_EX_STYLE(0),
        install_x,
        btn_y,
        install_w,
        btn_h,
        ID_INSTALL_BTN,
        body_font,
    );

    let chosen = Rc::new(RefCell::new(None));
    let state = Box::new(RefCell::new(DialogState {
        strings,
        default_dir,
        protected: path::protected_directories(),
        dpi,
        edit_hwnd,
        status_hwnd,
        install_hwnd,
        reset_hwnd,
        title_font,
        body_font,
        small_font,
        bg_brush,
        footer_brush,
        divider_brush,
        large_icon,
        status_error: false,
        chosen: Rc::clone(&chosen),
    }));
    let state_ptr = Box::into_raw(state);
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
    }

    refresh_validation(hwnd);

    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetFocus(Some(install_hwnd));
    }

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if !IsDialogMessageW(hwnd, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    let selected = chosen.borrow_mut().take();
    Ok(selected)
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let mut client = RECT::default();
            unsafe {
                let _ = GetClientRect(hwnd, &mut client);
            }
            if let Some(cell) = get_state(hwnd)
                && let Ok(state) = cell.try_borrow()
            {
                let footer_top = scale(FOOTER_TOP, state.dpi);
                let main_rect = RECT {
                    left: 0,
                    top: 0,
                    right: client.right,
                    bottom: footer_top,
                };
                let divider_rect = RECT {
                    left: 0,
                    top: footer_top,
                    right: client.right,
                    bottom: footer_top + 1,
                };
                let footer_rect = RECT {
                    left: 0,
                    top: footer_top + 1,
                    right: client.right,
                    bottom: client.bottom,
                };
                unsafe {
                    FillRect(hdc, &main_rect, state.bg_brush);
                    FillRect(hdc, &divider_rect, state.divider_brush);
                    FillRect(hdc, &footer_rect, state.footer_brush);
                    if !state.large_icon.is_invalid() {
                        let icon_size = scale(42, state.dpi);
                        let _ = DrawIconEx(
                            hdc,
                            scale(24, state.dpi),
                            scale(22, state.dpi),
                            state.large_icon,
                            icon_size,
                            icon_size,
                            0,
                            None,
                            DI_NORMAL,
                        );
                    }
                }
            }
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_CTLCOLORSTATIC => {
            let hdc = HDC(wparam.0 as *mut _);
            let control = HWND(lparam.0 as *mut _);
            if let Some(cell) = get_state(hwnd)
                && let Ok(state) = cell.try_borrow()
            {
                unsafe {
                    SetBkMode(hdc, TRANSPARENT);
                }
                if control == state.status_hwnd {
                    let color = if state.status_error {
                        COLOR_ERROR
                    } else {
                        COLOR_OK
                    };
                    unsafe {
                        SetTextColor(hdc, color);
                    }
                    return LRESULT(state.bg_brush.0 as isize);
                }
                let ctrl_id = unsafe { GetDlgCtrlID(control) };
                if ctrl_id == ID_FOOTER_NOTE {
                    unsafe {
                        SetTextColor(hdc, COLOR_MUTED);
                    }
                    return LRESULT(state.footer_brush.0 as isize);
                }
                if ctrl_id == ID_SUBTITLE_TEXT {
                    unsafe {
                        SetTextColor(hdc, COLOR_MUTED);
                    }
                    return LRESULT(state.bg_brush.0 as isize);
                }
                unsafe {
                    SetTextColor(hdc, COLOR_TITLE);
                }
                return LRESULT(state.bg_brush.0 as isize);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as i32;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            match id {
                ID_PATH_EDIT if code == EN_CHANGE => {
                    refresh_validation(hwnd);
                    LRESULT(0)
                }
                ID_BROWSE_BTN => {
                    on_browse(hwnd);
                    LRESULT(0)
                }
                ID_RESET_BTN => {
                    on_reset(hwnd);
                    LRESULT(0)
                }
                ID_INSTALL_BTN => {
                    on_install(hwnd);
                    LRESULT(0)
                }
                ID_CANCEL_BTN => {
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                    LRESULT(0)
                }
                _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
            }
        }
        WM_CLOSE => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let ptr =
                unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut RefCell<DialogState>;
            if !ptr.is_null() {
                drop(unsafe { Box::from_raw(ptr) });
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn get_state<'a>(hwnd: HWND) -> Option<&'a RefCell<DialogState>> {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<DialogState> };
    unsafe { ptr.as_ref() }
}

fn refresh_validation(hwnd: HWND) {
    let Some(cell) = get_state(hwnd) else {
        return;
    };
    let (edit_hwnd, status_hwnd, install_hwnd, reset_hwnd, strings, default_dir, protected) = {
        let Ok(state) = cell.try_borrow() else {
            return;
        };
        (
            state.edit_hwnd,
            state.status_hwnd,
            state.install_hwnd,
            state.reset_hwnd,
            state.strings,
            state.default_dir.clone(),
            state.protected.clone(),
        )
    };

    let current = read_window_text(edit_hwnd);
    let validation = path::validate_install_dir(&current, &protected);
    let (message, is_error, can_install) = match &validation {
        Ok(target) => {
            let msg = if target.upgrading {
                strings.upgrade_hint.to_owned()
            } else {
                strings.fresh_hint(available_space(&target.path))
            };
            (msg, false, true)
        }
        Err(error) => (strings.error(*error).to_owned(), true, false),
    };
    let is_default = path::paths_equal(Path::new(current.trim()), &default_dir);

    if let Ok(mut state) = cell.try_borrow_mut() {
        state.status_error = is_error;
    }

    let message_w = wide_null(&message);
    unsafe {
        let _ = SetWindowTextW(status_hwnd, PCWSTR(message_w.as_ptr()));
        let _ = InvalidateRect(Some(hwnd), None, true);
        let _ = EnableWindow(install_hwnd, can_install);
        let _ = EnableWindow(reset_hwnd, !is_default);
    }
}

fn on_browse(hwnd: HWND) {
    let Some(cell) = get_state(hwnd) else {
        return;
    };
    let (edit_hwnd, browse_title, default_dir) = {
        let Ok(state) = cell.try_borrow() else {
            return;
        };
        (
            state.edit_hwnd,
            state.strings.browse_title,
            state.default_dir.clone(),
        )
    };
    let current = read_window_text(edit_hwnd);
    let initial = path::nearest_existing_ancestor(Path::new(current.trim()))
        .or_else(|| path::nearest_existing_ancestor(&default_dir));
    if let Some(picked) = browse_for_folder(hwnd, initial.as_deref(), browse_title) {
        let target = path::apply_browsed_folder(&picked);
        let text_w = wide_null(&target.to_string_lossy());
        unsafe {
            let _ = SetWindowTextW(edit_hwnd, PCWSTR(text_w.as_ptr()));
        }
        refresh_validation(hwnd);
    }
}

fn on_reset(hwnd: HWND) {
    let Some(cell) = get_state(hwnd) else {
        return;
    };
    let (edit_hwnd, default_dir) = {
        let Ok(state) = cell.try_borrow() else {
            return;
        };
        (state.edit_hwnd, state.default_dir.clone())
    };
    let text_w = wide_null(&default_dir.to_string_lossy());
    unsafe {
        let _ = SetWindowTextW(edit_hwnd, PCWSTR(text_w.as_ptr()));
    }
    refresh_validation(hwnd);
}

fn on_install(hwnd: HWND) {
    let Some(cell) = get_state(hwnd) else {
        return;
    };
    let (edit_hwnd, protected) = {
        let Ok(state) = cell.try_borrow() else {
            return;
        };
        (state.edit_hwnd, state.protected.clone())
    };
    let current = read_window_text(edit_hwnd);
    let Ok(target) = path::validate_install_dir(&current, &protected) else {
        refresh_validation(hwnd);
        return;
    };
    if let Ok(state) = cell.try_borrow()
        && let Ok(mut chosen) = state.chosen.try_borrow_mut()
    {
        *chosen = Some(target.path);
    }
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

fn browse_for_folder(owner: HWND, initial: Option<&Path>, title: &str) -> Option<PathBuf> {
    unsafe {
        let com_init =
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok();
        let result = (|| -> Option<PathBuf> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let mut options = dialog.GetOptions().ok()?;
            options |= FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST;
            dialog.SetOptions(options).ok()?;

            let title_w = wide_null(title);
            let _ = dialog.SetTitle(PCWSTR(title_w.as_ptr()));

            if let Some(dir) = initial {
                let dir_w = wide_null(&dir.to_string_lossy());
                if let Ok(item) =
                    SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(dir_w.as_ptr()), None)
                {
                    let _ = dialog.SetFolder(&item);
                }
            }

            if dialog.Show(Some(owner)).is_err() {
                return None;
            }
            let item = dialog.GetResult().ok()?;
            let raw: PWSTR = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            if raw.0.is_null() {
                return None;
            }
            let path = pwstr_to_path(raw);
            CoTaskMemFree(Some(raw.0.cast()));
            Some(path)
        })();
        if com_init {
            CoUninitialize();
        }
        result
    }
}

fn available_space(target: &Path) -> Option<u64> {
    let ancestor = path::nearest_existing_ancestor(target)?;
    let path_w = wide_null(&ancestor.to_string_lossy());
    let mut free_for_caller = 0u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(path_w.as_ptr()),
            Some(&mut free_for_caller),
            None,
            None,
        )
        .is_ok()
    };
    ok.then_some(free_for_caller)
}

fn format_bytes(bytes: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    if bytes as f64 >= GIB {
        format!("{:.1} GB", bytes as f64 / GIB)
    } else {
        format!("{:.0} MB", (bytes as f64 / MIB).max(1.0))
    }
}

#[allow(clippy::too_many_arguments)]
fn create_child(
    parent: HWND,
    instance: windows::Win32::Foundation::HINSTANCE,
    class: &str,
    text: &str,
    style: WINDOW_STYLE,
    ex_style: WINDOW_EX_STYLE,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    id: i32,
    font: HFONT,
) -> HWND {
    let class_w = wide_null(class);
    let text_w = wide_null(text);
    let menu = if id != 0 {
        Some(HMENU(id as isize as *mut _))
    } else {
        None
    };
    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            PCWSTR(class_w.as_ptr()),
            PCWSTR(text_w.as_ptr()),
            style,
            x,
            y,
            width,
            height,
            Some(parent),
            menu,
            Some(instance),
            None,
        )
        .unwrap_or_default()
    };
    if !hwnd.is_invalid() && !font.is_invalid() {
        unsafe {
            let _ = SendMessageW(
                hwnd,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            );
        }
    }
    hwnd
}

fn create_font(face: &str, height: i32, weight: i32) -> HFONT {
    let face_w = wide_null(face);
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            PCWSTR(face_w.as_ptr()),
        )
    }
}

fn center_on_primary_monitor(width: i32, height: i32) -> (i32, i32) {
    let monitor = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() } {
        let work = info.rcWork;
        let x = work.left + ((work.right - work.left) - width) / 2;
        let y = work.top + ((work.bottom - work.top) - height) / 2;
        (x.max(work.left), y.max(work.top))
    } else {
        (120, 120)
    }
}

fn read_window_text(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buffer = vec![0u16; len as usize + 1];
        let copied = GetWindowTextW(hwnd, &mut buffer);
        OsString::from_wide(&buffer[..copied as usize])
            .to_string_lossy()
            .into_owned()
    }
}

fn pwstr_to_path(raw: PWSTR) -> PathBuf {
    let mut len = 0usize;
    unsafe {
        while *raw.0.add(len) != 0 {
            len += 1;
        }
        let slice = ptr::slice_from_raw_parts(raw.0, len);
        PathBuf::from(OsString::from_wide(&*slice))
    }
}

fn scale(logical: i32, dpi: u32) -> i32 {
    ((logical as i64 * dpi as i64) + 48) as i32 / 96
}

fn wide_null(text: &str) -> Vec<u16> {
    std::ffi::OsStr::new(text)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}
