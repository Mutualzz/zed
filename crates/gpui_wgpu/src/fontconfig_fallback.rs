use std::ffi::{CStr, c_int};
use std::ptr;

use fontconfig_sys::constants::{FC_CHARSET, FC_FAMILY, FC_LANG, FC_SCALABLE};
use fontconfig_sys::{
    FcBool, FcChar8, FcCharSet, FcCharSetAddChar, FcCharSetCreate, FcCharSetDestroy,
    FcCharSetHasChar, FcConfigSubstitute, FcDefaultSubstitute, FcFontSetDestroy, FcFontSort,
    FcMatchPattern, FcPattern, FcPatternAddBool, FcPatternAddCharSet, FcPatternAddString,
    FcPatternCreate, FcPatternDestroy, FcPatternGetCharSet, FcPatternGetString, FcResult,
    FcResultMatch,
};
use unicode_properties::{EmojiStatus, UnicodeEmoji};

const MAX_CANDIDATE_FAMILIES: usize = 8;
const EMOJI_LANGUAGE: &CStr = c"und-zsye";
const VARIATION_SELECTOR_TEXT: char = '\u{FE0E}';
const VARIATION_SELECTOR_EMOJI: char = '\u{FE0F}';
const FONTCONFIG_TRUE: FcBool = 1;

pub(crate) fn is_emoji_grapheme(grapheme: &str) -> bool {
    if grapheme.contains(VARIATION_SELECTOR_EMOJI) {
        return true;
    }
    if grapheme.contains(VARIATION_SELECTOR_TEXT) {
        return false;
    }
    grapheme.chars().next().is_some_and(|character| {
        matches!(
            character.emoji_status(),
            EmojiStatus::EmojiPresentation
                | EmojiStatus::EmojiPresentationAndModifierBase
                | EmojiStatus::EmojiPresentationAndEmojiComponent
                | EmojiStatus::EmojiPresentationAndModifierAndEmojiComponent
        )
    })
}

pub(crate) fn fallback_families(character: char, emoji: bool) -> Vec<String> {
    let mut families = Vec::new();
    unsafe {
        let pattern = FcPatternCreate();
        if pattern.is_null() {
            return families;
        }
        let charset = FcCharSetCreate();
        if charset.is_null() {
            FcPatternDestroy(pattern);
            return families;
        }
        FcCharSetAddChar(charset, character as u32);
        FcPatternAddCharSet(pattern, FC_CHARSET.as_ptr(), charset);
        FcPatternAddBool(pattern, FC_SCALABLE.as_ptr(), FONTCONFIG_TRUE);
        if emoji {
            FcPatternAddString(
                pattern,
                FC_LANG.as_ptr(),
                EMOJI_LANGUAGE.as_ptr().cast::<FcChar8>(),
            );
        }
        FcConfigSubstitute(ptr::null_mut(), pattern, FcMatchPattern);
        FcDefaultSubstitute(pattern);

        let mut result: FcResult = FcResultMatch;
        let font_set = FcFontSort(ptr::null_mut(), pattern, 0, ptr::null_mut(), &mut result);
        if !font_set.is_null() {
            let font_count = usize::try_from((*font_set).nfont as c_int).unwrap_or_default();
            let fonts = std::slice::from_raw_parts((*font_set).fonts, font_count);
            for &font in fonts {
                if families.len() >= MAX_CANDIDATE_FAMILIES {
                    break;
                }
                if !pattern_has_character(font, character) {
                    continue;
                }
                if let Some(name) = pattern_family(font)
                    && !families.contains(&name)
                {
                    families.push(name);
                }
            }
            FcFontSetDestroy(font_set);
        }

        FcCharSetDestroy(charset);
        FcPatternDestroy(pattern);
    }
    families
}

unsafe fn pattern_has_character(font: *mut FcPattern, character: char) -> bool {
    let mut charset: *mut FcCharSet = ptr::null_mut();
    unsafe {
        FcPatternGetCharSet(font, FC_CHARSET.as_ptr(), 0, &mut charset) == FcResultMatch
            && !charset.is_null()
            && FcCharSetHasChar(charset, character as u32) != 0
    }
}

unsafe fn pattern_family(font: *mut FcPattern) -> Option<String> {
    let mut name: *mut FcChar8 = ptr::null_mut();
    unsafe {
        if FcPatternGetString(font, FC_FAMILY.as_ptr(), 0, &mut name) != FcResultMatch
            || name.is_null()
        {
            return None;
        }
        CStr::from_ptr(name.cast()).to_str().ok().map(str::to_owned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emoji_graphemes_follow_presentation_and_variation_selectors() {
        assert!(is_emoji_grapheme("\u{1F4F7}"));
        assert!(is_emoji_grapheme("\u{2699}\u{FE0F}"));
        assert!(!is_emoji_grapheme("\u{2699}"));
        assert!(!is_emoji_grapheme("\u{1F4F7}\u{FE0E}"));
        assert!(!is_emoji_grapheme("\u{1D5A2}"));
        assert!(is_emoji_grapheme("\u{1F44B}\u{1F3FD}"));
    }
}
