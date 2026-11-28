use std::sync::OnceLock;

use anyhow::Context;
use gpui_util::ResultExt;
use windows::{
    UI::{
        Color,
        ViewManagement::{UIColorType, UISettings},
    },
    Win32::{
        Foundation::*, Graphics::Dwm::*, System::LibraryLoader::LoadLibraryA,
        UI::WindowsAndMessaging::*,
    },
    core::{BOOL, PCSTR},
};

use crate::*;
use gpui::*;

pub(crate) trait HiLoWord {
    fn hiword(&self) -> u16;
    fn loword(&self) -> u16;
    fn signed_hiword(&self) -> i16;
    fn signed_loword(&self) -> i16;
}

impl HiLoWord for WPARAM {
    fn hiword(&self) -> u16 {
        ((self.0 >> 16) & 0xFFFF) as u16
    }

    fn loword(&self) -> u16 {
        (self.0 & 0xFFFF) as u16
    }

    fn signed_hiword(&self) -> i16 {
        ((self.0 >> 16) & 0xFFFF) as i16
    }

    fn signed_loword(&self) -> i16 {
        (self.0 & 0xFFFF) as i16
    }
}

impl HiLoWord for LPARAM {
    fn hiword(&self) -> u16 {
        ((self.0 >> 16) & 0xFFFF) as u16
    }

    fn loword(&self) -> u16 {
        (self.0 & 0xFFFF) as u16
    }

    fn signed_hiword(&self) -> i16 {
        ((self.0 >> 16) & 0xFFFF) as i16
    }

    fn signed_loword(&self) -> i16 {
        (self.0 & 0xFFFF) as i16
    }
}

pub(crate) unsafe fn get_window_long(hwnd: HWND, nindex: WINDOW_LONG_PTR_INDEX) -> isize {
    #[cfg(target_pointer_width = "64")]
    unsafe {
        GetWindowLongPtrW(hwnd, nindex)
    }
    #[cfg(target_pointer_width = "32")]
    unsafe {
        GetWindowLongW(hwnd, nindex) as isize
    }
}

pub(crate) unsafe fn set_window_long(
    hwnd: HWND,
    nindex: WINDOW_LONG_PTR_INDEX,
    dwnewlong: isize,
) -> isize {
    #[cfg(target_pointer_width = "64")]
    unsafe {
        SetWindowLongPtrW(hwnd, nindex, dwnewlong)
    }
    #[cfg(target_pointer_width = "32")]
    unsafe {
        SetWindowLongW(hwnd, nindex, dwnewlong as i32) as isize
    }
}

pub(crate) fn windows_credentials_target_name(url: &str) -> String {
    format!("zed:url={}", url)
}

const HAND_GRAB_CURSOR: &[u8] = include_bytes!("cursors/hand_grab.cur");
const HAND_GRABBING_CURSOR: &[u8] = include_bytes!("cursors/hand_grabbing.cur");
const CURSOR_HEADER_BYTES: usize = 6;
const CURSOR_ENTRY_BYTES: usize = 16;
const CURSOR_RESOURCE_VERSION: u32 = 0x0003_0000;

fn cursor_resource(file: &[u8]) -> Option<Vec<u8>> {
    let word = |offset: usize| Some(u16::from_le_bytes(*file.get(offset..)?.first_chunk()?));
    let double_word = |offset: usize| Some(u32::from_le_bytes(*file.get(offset..)?.first_chunk()?));
    let count = word(4)? as usize;
    let largest_entry = (0..count)
        .map(|index| CURSOR_HEADER_BYTES + index * CURSOR_ENTRY_BYTES)
        .max_by_key(|entry| double_word(entry + 8))?;
    let hotspot = file.get(largest_entry + 4..largest_entry + 8)?;
    let size = double_word(largest_entry + 8)? as usize;
    let start = double_word(largest_entry + 12)? as usize;
    Some([hotspot, file.get(start..start.checked_add(size)?)?].concat())
}

fn create_cursor(file: &[u8]) -> anyhow::Result<HCURSOR> {
    let resource = cursor_resource(file).context("malformed cursor file")?;
    let icon = unsafe {
        CreateIconFromResourceEx(
            &resource,
            false,
            CURSOR_RESOURCE_VERSION,
            0,
            0,
            LR_DEFAULTSIZE,
        )
    }?;
    Ok(HCURSOR(icon.0))
}

pub(crate) fn load_cursor(style: CursorStyle) -> Option<HCURSOR> {
    static ARROW: OnceLock<SafeCursor> = OnceLock::new();
    static IBEAM: OnceLock<SafeCursor> = OnceLock::new();
    static CROSS: OnceLock<SafeCursor> = OnceLock::new();
    static HAND: OnceLock<SafeCursor> = OnceLock::new();
    static SIZEWE: OnceLock<SafeCursor> = OnceLock::new();
    static SIZENS: OnceLock<SafeCursor> = OnceLock::new();
    static SIZENWSE: OnceLock<SafeCursor> = OnceLock::new();
    static SIZENESW: OnceLock<SafeCursor> = OnceLock::new();
    static NO: OnceLock<SafeCursor> = OnceLock::new();
    static HAND_GRAB: OnceLock<SafeCursor> = OnceLock::new();
    static HAND_GRABBING: OnceLock<SafeCursor> = OnceLock::new();
    let bundled = match style {
        CursorStyle::OpenHand => Some((&HAND_GRAB, HAND_GRAB_CURSOR)),
        CursorStyle::ClosedHand => Some((&HAND_GRABBING, HAND_GRABBING_CURSOR)),
        _ => None,
    };
    if let Some((lock, file)) = bundled {
        let cursor =
            **lock.get_or_init(|| create_cursor(file).log_err().unwrap_or_default().into());
        if !cursor.is_invalid() {
            return Some(cursor);
        }
    }
    let (lock, name) = match style {
        CursorStyle::IBeam | CursorStyle::IBeamCursorForVerticalLayout => (&IBEAM, IDC_IBEAM),
        CursorStyle::Crosshair => (&CROSS, IDC_CROSS),
        CursorStyle::PointingHand | CursorStyle::DragLink => (&HAND, IDC_HAND),
        CursorStyle::ResizeLeft
        | CursorStyle::ResizeRight
        | CursorStyle::ResizeLeftRight
        | CursorStyle::ResizeColumn => (&SIZEWE, IDC_SIZEWE),
        CursorStyle::ResizeUp
        | CursorStyle::ResizeDown
        | CursorStyle::ResizeUpDown
        | CursorStyle::ResizeRow => (&SIZENS, IDC_SIZENS),
        CursorStyle::ResizeUpLeftDownRight => (&SIZENWSE, IDC_SIZENWSE),
        CursorStyle::ResizeUpRightDownLeft => (&SIZENESW, IDC_SIZENESW),
        CursorStyle::OperationNotAllowed => (&NO, IDC_NO),
        _ => (&ARROW, IDC_ARROW),
    };
    Some(
        *(*lock.get_or_init(|| {
            HCURSOR(
                unsafe { LoadImageW(None, name, IMAGE_CURSOR, 0, 0, LR_DEFAULTSIZE | LR_SHARED) }
                    .log_err()
                    .unwrap_or_default()
                    .0,
            )
            .into()
        })),
    )
}

/// This function is used to configure the dark mode for the window built-in title bar.
pub(crate) fn configure_dwm_dark_mode(hwnd: HWND, appearance: WindowAppearance) {
    let dark_mode_enabled: BOOL = match appearance {
        WindowAppearance::Dark | WindowAppearance::VibrantDark => true.into(),
        WindowAppearance::Light | WindowAppearance::VibrantLight => false.into(),
    };
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_mode_enabled as *const _ as _,
            std::mem::size_of::<BOOL>() as u32,
        )
        .log_err();
    }
}

#[inline]
pub(crate) fn logical_point(x: f32, y: f32, scale_factor: f32) -> Point<Pixels> {
    Point {
        x: px(x / scale_factor),
        y: px(y / scale_factor),
    }
}

// https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/apply-windows-themes
#[inline]
pub(crate) fn system_appearance() -> Result<WindowAppearance> {
    let ui_settings = UISettings::new()?;
    let foreground_color = ui_settings.GetColorValue(UIColorType::Foreground)?;
    // If the foreground is light, then is_color_light will evaluate to true,
    // meaning Dark mode is enabled.
    if is_color_light(&foreground_color) {
        Ok(WindowAppearance::Dark)
    } else {
        Ok(WindowAppearance::Light)
    }
}

#[inline(always)]
fn is_color_light(color: &Color) -> bool {
    ((5 * color.G as u32) + (2 * color.R as u32) + color.B as u32) > (8 * 128)
}

pub(crate) fn with_dll_library<R, F>(dll_name: PCSTR, f: F) -> Result<R>
where
    F: FnOnce(HMODULE) -> Result<R>,
{
    let library = unsafe {
        LoadLibraryA(dll_name).with_context(|| format!("Loading dll: {}", dll_name.display()))?
    };
    let result = f(library);
    unsafe {
        FreeLibrary(library)
            .with_context(|| format!("Freeing dll: {}", dll_name.display()))
            .log_err();
    }
    result
}

#[cfg(test)]
mod cursor_tests {
    use super::{
        HAND_GRAB_CURSOR, HAND_GRABBING_CURSOR, create_cursor, cursor_resource, load_cursor,
    };
    use anyhow::Context as _;
    use gpui::CursorStyle;
    use windows::Win32::UI::WindowsAndMessaging::{GetIconInfo, HICON, ICONINFO};

    #[test]
    fn bundled_hand_cursors_load_with_their_hotspot() -> anyhow::Result<()> {
        for file in [HAND_GRAB_CURSOR, HAND_GRABBING_CURSOR] {
            let resource = cursor_resource(file).context("malformed cursor file")?;
            assert_eq!(resource.get(..4), Some([13, 0, 13, 0].as_slice()));
            let cursor = create_cursor(file)?;
            let mut info = ICONINFO::default();
            unsafe { GetIconInfo(HICON(cursor.0), &mut info) }?;
            assert!(!info.fIcon.as_bool());
            assert!(!info.hbmColor.is_invalid());
        }
        Ok(())
    }

    #[test]
    fn grab_cursors_differ_from_the_arrow() {
        let arrow = load_cursor(CursorStyle::Arrow);
        assert_ne!(load_cursor(CursorStyle::OpenHand), arrow);
        assert_ne!(load_cursor(CursorStyle::ClosedHand), arrow);
    }

    #[test]
    fn malformed_cursor_files_are_rejected() {
        assert!(cursor_resource(&[]).is_none());
        assert!(cursor_resource(HAND_GRAB_CURSOR.get(..40).unwrap_or_default()).is_none());
    }
}
