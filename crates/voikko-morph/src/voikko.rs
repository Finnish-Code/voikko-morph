//! Thin libvoikko FFI. Only this file maps Voikko's keys (BASEFORM, CLASS, SIJAMUOTO, …) to the
//! protocol's generic fields (`Reading`); the protocol does not see Voikko's structures.
//!
//! SPDX-License-Identifier: GPL-2.0-or-later
use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use voikko_morph_client::protocol::{bases_from_wordbases, Reading};

#[repr(C)]
struct VoikkoHandle {
    _p: [u8; 0],
}
#[repr(C)]
struct VoikkoMorAnalysis {
    _p: [u8; 0],
}

#[link(name = "voikko")]
extern "C" {
    fn voikkoInit(error: *mut *const c_char, langcode: *const c_char, path: *const c_char) -> *mut VoikkoHandle;
    fn voikkoTerminate(h: *mut VoikkoHandle);
    fn voikkoAnalyzeWordCstr(h: *mut VoikkoHandle, word: *const c_char) -> *mut *mut VoikkoMorAnalysis;
    fn voikko_free_mor_analysis(a: *mut *mut VoikkoMorAnalysis);
    fn voikko_mor_analysis_value_cstr(a: *const VoikkoMorAnalysis, key: *const c_char) -> *mut c_char;
    fn voikko_free_mor_analysis_value_cstr(v: *mut c_char);
    fn voikkoGetVersion() -> *const c_char;
}

/// Longest word analyzed, in bytes; a longer word gets an empty list of readings.
const MAX_WORD_BYTES: usize = 255;

/// A Voikko handle. Not thread-safe; the process uses it from one thread.
pub struct Voikko {
    h: *mut VoikkoHandle,
}

impl Voikko {
    /// Opens the dictionary of the language `lang`. Error: Voikko's own error text.
    pub fn new(lang: &str) -> Result<Voikko, String> {
        let code = CString::new(lang).map_err(|_| "language tag contains NUL".to_string())?;
        let mut err: *const c_char = std::ptr::null();
        // SAFETY: the arguments are valid C strings or NULL (the default search path).
        let h = unsafe { voikkoInit(&mut err, code.as_ptr(), std::ptr::null()) };
        if h.is_null() {
            // SAFETY: Voikko reports an error as a static C string or NULL.
            let why = if err.is_null() { String::new() } else { unsafe { CStr::from_ptr(err) }.to_string_lossy().into_owned() };
            return Err(why);
        }
        Ok(Voikko { h })
    }

    /// The libvoikko version.
    pub fn version() -> String {
        // SAFETY: returns a static string or NULL.
        let v = unsafe { voikkoGetVersion() };
        if v.is_null() {
            return String::new();
        }
        // SAFETY: see above.
        unsafe { CStr::from_ptr(v) }.to_string_lossy().into_owned()
    }

    /// The readings of a word as generic fields. Empty = Voikko does not know the word.
    pub fn analyze(&self, word: &str) -> Vec<Reading> {
        let mut out = Vec::new();
        if word.len() > MAX_WORD_BYTES {
            return out;
        }
        let Ok(cw) = CString::new(word) else { return out };
        // SAFETY: the handle is alive (`Drop` releases it); the list and the values are freed with
        // Voikko's own functions.
        unsafe {
            let list = voikkoAnalyzeWordCstr(self.h, cw.as_ptr());
            if list.is_null() {
                return out;
            }
            let mut i = 0;
            loop {
                let a = *list.add(i);
                if a.is_null() {
                    break;
                }
                let get = |k: &str| -> String {
                    let Ok(ck) = CString::new(k) else { return String::new() };
                    let v = voikko_mor_analysis_value_cstr(a, ck.as_ptr());
                    if v.is_null() {
                        return String::new();
                    }
                    let s = CStr::from_ptr(v).to_string_lossy().into_owned();
                    voikko_free_mor_analysis_value_cstr(v);
                    s
                };
                let mut r = Reading::new(get("BASEFORM"));
                r.class = get("CLASS");
                r.case = get("SIJAMUOTO");
                r.number = get("NUMBER");
                r.mood = get("MOOD");
                r.person = get("PERSON");
                r.tense = get("TENSE");
                r.question = get("KYSYMYSLIITE") == "true";
                r.wordbases = get("WORDBASES");
                r.participle = get("PARTICIPLE");
                r.bases = bases_from_wordbases(&r.wordbases);
                out.push(r);
                i += 1;
            }
            voikko_free_mor_analysis(list);
        }
        out
    }
}

impl Drop for Voikko {
    fn drop(&mut self) {
        // SAFETY: the handle was created by `voikkoInit` and has not been released.
        unsafe { voikkoTerminate(self.h) }
    }
}
