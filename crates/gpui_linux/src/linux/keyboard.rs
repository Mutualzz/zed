use gpui::{PlatformKeyboardLayout, SharedString};

#[derive(Clone)]
pub(crate) struct LinuxKeyboardLayout {
    name: SharedString,
}

impl PlatformKeyboardLayout for LinuxKeyboardLayout {
    fn id(&self) -> &str {
        &self.name
    }

    fn name(&self) -> &str {
        &self.name
    }
}

impl LinuxKeyboardLayout {
    pub(crate) fn new(name: SharedString) -> Self {
        Self { name }
    }
}

/// Names the physical key of an XKB keycode (evdev code + 8) like the DOM `KeyboardEvent.code`,
/// following Chromium's `dom_code_data.inc`.
#[cfg(any(feature = "wayland", feature = "x11"))]
pub(crate) fn dom_code(keycode: u32) -> Option<&'static str> {
    Some(match keycode {
        0x09 => "Escape",
        0x0a => "Digit1",
        0x0b => "Digit2",
        0x0c => "Digit3",
        0x0d => "Digit4",
        0x0e => "Digit5",
        0x0f => "Digit6",
        0x10 => "Digit7",
        0x11 => "Digit8",
        0x12 => "Digit9",
        0x13 => "Digit0",
        0x14 => "Minus",
        0x15 => "Equal",
        0x16 => "Backspace",
        0x17 => "Tab",
        0x18 => "KeyQ",
        0x19 => "KeyW",
        0x1a => "KeyE",
        0x1b => "KeyR",
        0x1c => "KeyT",
        0x1d => "KeyY",
        0x1e => "KeyU",
        0x1f => "KeyI",
        0x20 => "KeyO",
        0x21 => "KeyP",
        0x22 => "BracketLeft",
        0x23 => "BracketRight",
        0x24 => "Enter",
        0x25 => "ControlLeft",
        0x26 => "KeyA",
        0x27 => "KeyS",
        0x28 => "KeyD",
        0x29 => "KeyF",
        0x2a => "KeyG",
        0x2b => "KeyH",
        0x2c => "KeyJ",
        0x2d => "KeyK",
        0x2e => "KeyL",
        0x2f => "Semicolon",
        0x30 => "Quote",
        0x31 => "Backquote",
        0x32 => "ShiftLeft",
        0x33 => "Backslash",
        0x34 => "KeyZ",
        0x35 => "KeyX",
        0x36 => "KeyC",
        0x37 => "KeyV",
        0x38 => "KeyB",
        0x39 => "KeyN",
        0x3a => "KeyM",
        0x3b => "Comma",
        0x3c => "Period",
        0x3d => "Slash",
        0x3e => "ShiftRight",
        0x3f => "NumpadMultiply",
        0x40 => "AltLeft",
        0x41 => "Space",
        0x42 => "CapsLock",
        0x43 => "F1",
        0x44 => "F2",
        0x45 => "F3",
        0x46 => "F4",
        0x47 => "F5",
        0x48 => "F6",
        0x49 => "F7",
        0x4a => "F8",
        0x4b => "F9",
        0x4c => "F10",
        0x4d => "NumLock",
        0x4e => "ScrollLock",
        0x4f => "Numpad7",
        0x50 => "Numpad8",
        0x51 => "Numpad9",
        0x52 => "NumpadSubtract",
        0x53 => "Numpad4",
        0x54 => "Numpad5",
        0x55 => "Numpad6",
        0x56 => "NumpadAdd",
        0x57 => "Numpad1",
        0x58 => "Numpad2",
        0x59 => "Numpad3",
        0x5a => "Numpad0",
        0x5b => "NumpadDecimal",
        0x5d => "Lang5",
        0x5e => "IntlBackslash",
        0x5f => "F11",
        0x60 => "F12",
        0x61 => "IntlRo",
        0x62 => "Lang3",
        0x63 => "Lang4",
        0x64 => "Convert",
        0x65 => "KanaMode",
        0x66 => "NonConvert",
        0x68 => "NumpadEnter",
        0x69 => "ControlRight",
        0x6a => "NumpadDivide",
        0x6b => "PrintScreen",
        0x6c => "AltRight",
        0x6e => "Home",
        0x6f => "ArrowUp",
        0x70 => "PageUp",
        0x71 => "ArrowLeft",
        0x72 => "ArrowRight",
        0x73 => "End",
        0x74 => "ArrowDown",
        0x75 => "PageDown",
        0x76 => "Insert",
        0x77 => "Delete",
        0x79 => "AudioVolumeMute",
        0x7a => "AudioVolumeDown",
        0x7b => "AudioVolumeUp",
        0x7c => "Power",
        0x7d => "NumpadEqual",
        0x7f => "Pause",
        0x80 => "ShowAllWindows",
        0x81 => "NumpadComma",
        0x82 => "Lang1",
        0x83 => "Lang2",
        0x84 => "IntlYen",
        0x85 => "MetaLeft",
        0x86 => "MetaRight",
        0x87 => "ContextMenu",
        0x88 => "BrowserStop",
        0x89 => "Again",
        0x8b => "Undo",
        0x8c => "Select",
        0x8d => "Copy",
        0x8e => "Open",
        0x8f => "Paste",
        0x90 => "Find",
        0x91 => "Cut",
        0x92 => "Help",
        0x94 => "LaunchApp2",
        0x96 => "Sleep",
        0x97 => "WakeUp",
        0x98 => "LaunchApp1",
        0xa3 => "LaunchMail",
        0xa4 => "BrowserFavorites",
        0xa6 => "BrowserBack",
        0xa7 => "BrowserForward",
        0xa9 => "Eject",
        0xab => "MediaTrackNext",
        0xac => "MediaPlayPause",
        0xad => "MediaTrackPrevious",
        0xae => "MediaStop",
        0xaf => "MediaRecord",
        0xb0 => "MediaRewind",
        0xb3 => "MediaSelect",
        0xb4 => "BrowserHome",
        0xb5 => "BrowserRefresh",
        0xbb => "NumpadParenLeft",
        0xbc => "NumpadParenRight",
        0xbf => "F13",
        0xc0 => "F14",
        0xc1 => "F15",
        0xc2 => "F16",
        0xc3 => "F17",
        0xc4 => "F18",
        0xc5 => "F19",
        0xc6 => "F20",
        0xc7 => "F21",
        0xc8 => "F22",
        0xc9 => "F23",
        0xca => "F24",
        0xd1 => "MediaPause",
        0xd7 => "MediaPlay",
        0xd8 => "MediaFastForward",
        0xe1 => "BrowserSearch",
        0xe8 => "BrightnessDown",
        0xe9 => "BrightnessUp",
        0xeb => "DisplayToggleIntExt",
        0xef => "MailSend",
        0xf0 => "MailReply",
        0xf1 => "MailForward",
        0x17c => "ZoomToggle",
        0x1d8 => "Fn",
        0x24b => "LaunchControlPanel",
        0x24c => "SelectTask",
        0x24d => "LaunchScreenSaver",
        0x24f => "LaunchAssistant",
        0x250 => "KeyboardLayoutSelect",
        _ => return None,
    })
}

#[cfg(all(test, any(feature = "wayland", feature = "x11")))]
mod dom_code_tests {
    use super::dom_code;

    #[test]
    fn xkb_keycodes_map_to_dom_codes() {
        assert_eq!(dom_code(38), Some("KeyA"));
        assert_eq!(dom_code(19), Some("Digit0"));
        assert_eq!(dom_code(90), Some("Numpad0"));
        assert_eq!(dom_code(65), Some("Space"));
        assert_eq!(dom_code(66), Some("CapsLock"));
        assert_eq!(dom_code(50), Some("ShiftLeft"));
        assert_eq!(dom_code(62), Some("ShiftRight"));
        assert_eq!(dom_code(37), Some("ControlLeft"));
        assert_eq!(dom_code(105), Some("ControlRight"));
        assert_eq!(dom_code(108), Some("AltRight"));
        assert_eq!(dom_code(133), Some("MetaLeft"));
        assert_eq!(dom_code(0), None);
    }
}
