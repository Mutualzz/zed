use std::ffi::{CStr, CString};
use std::ptr;

use fontconfig_sys::constants::{
    FC_CHARSET, FC_FAMILY, FC_SLANT, FC_SLANT_ITALIC, FC_SLANT_ROMAN, FC_WEIGHT,
};
use fontconfig_sys::{
    FcChar8, FcCharSet, FcCharSetAddChar, FcCharSetCreate, FcCharSetDestroy, FcCharSetHasChar,
    FcConfigSubstitute, FcDefaultSubstitute, FcFontSetDestroy, FcFontSort, FcMatchPattern,
    FcPattern, FcPatternAddCharSet, FcPatternAddInteger, FcPatternAddString, FcPatternCreate,
    FcPatternDestroy, FcPatternGetCharSet, FcPatternGetString, FcResult, FcResultMatch,
};

const OPENTYPE_TO_FONTCONFIG_WEIGHTS: [(f32, f32); 11] = [
    (100.0, 0.0),
    (200.0, 40.0),
    (300.0, 50.0),
    (350.0, 55.0),
    (380.0, 75.0),
    (400.0, 80.0),
    (500.0, 100.0),
    (600.0, 180.0),
    (700.0, 200.0),
    (800.0, 205.0),
    (900.0, 210.0),
];

const MAX_CANDIDATE_FAMILIES: usize = 8;

pub(crate) fn fallback_families(
    family: &str,
    character: char,
    weight: u16,
    italic: bool,
) -> Vec<String> {
    let Ok(family) = CString::new(family) else {
        return Vec::new();
    };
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
        FcPatternAddString(
            pattern,
            FC_FAMILY.as_ptr(),
            family.as_ptr().cast::<FcChar8>(),
        );
        FcPatternAddCharSet(pattern, FC_CHARSET.as_ptr(), charset);
        FcPatternAddInteger(
            pattern,
            FC_WEIGHT.as_ptr(),
            fontconfig_weight(weight as f32).round() as i32,
        );
        FcPatternAddInteger(
            pattern,
            FC_SLANT.as_ptr(),
            if italic {
                FC_SLANT_ITALIC
            } else {
                FC_SLANT_ROMAN
            },
        );
        FcConfigSubstitute(ptr::null_mut(), pattern, FcMatchPattern);
        FcDefaultSubstitute(pattern);

        let mut result: FcResult = FcResultMatch;
        let font_set = FcFontSort(ptr::null_mut(), pattern, 0, ptr::null_mut(), &mut result);
        if !font_set.is_null() {
            let fonts = std::slice::from_raw_parts((*font_set).fonts, (*font_set).nfont as usize);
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

fn fontconfig_weight(opentype_weight: f32) -> f32 {
    let (first_opentype, first_fontconfig) = OPENTYPE_TO_FONTCONFIG_WEIGHTS[0];
    if opentype_weight <= first_opentype {
        return first_fontconfig;
    }
    for pair in OPENTYPE_TO_FONTCONFIG_WEIGHTS.windows(2) {
        let (lower_opentype, lower_fontconfig) = pair[0];
        let (upper_opentype, upper_fontconfig) = pair[1];
        if opentype_weight <= upper_opentype {
            let progress = (opentype_weight - lower_opentype) / (upper_opentype - lower_opentype);
            return lower_fontconfig + progress * (upper_fontconfig - lower_fontconfig);
        }
    }
    OPENTYPE_TO_FONTCONFIG_WEIGHTS[OPENTYPE_TO_FONTCONFIG_WEIGHTS.len() - 1].1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opentype_weights_map_to_fontconfig_weights() {
        assert_eq!(fontconfig_weight(400.0), 80.0);
        assert_eq!(fontconfig_weight(500.0), 100.0);
        assert_eq!(fontconfig_weight(600.0), 180.0);
        assert_eq!(fontconfig_weight(700.0), 200.0);
        assert_eq!(fontconfig_weight(950.0), 210.0);
        assert_eq!(fontconfig_weight(50.0), 0.0);
        assert_eq!(fontconfig_weight(450.0), 90.0);
    }
}
