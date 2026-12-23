//! The operating system's dictionary.

/// What the system's dictionary says of `word`, as one block of text. `None`
/// when it has nothing, or on a system without one we can call.
pub fn system_definition(word: &str) -> Option<String> {
    #[cfg(target_os = "macos")]
    return macos::definition(word);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = word;
        None
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::c_void;

    use core_foundation::base::{CFRange, TCFType};
    use core_foundation::string::{CFString, CFStringRef};

    #[link(name = "CoreServices", kind = "framework")]
    unsafe extern "C" {
        /// A null dictionary means the ones turned on in Dictionary.app.
        fn DCSCopyTextDefinition(dictionary: *const c_void, text: CFStringRef, range: CFRange) -> CFStringRef;
    }

    pub fn definition(word: &str) -> Option<String> {
        if word.is_empty() {
            return None;
        }
        let text = CFString::new(word);
        let range = CFRange { location: 0, length: text.char_len() };
        // SAFETY: `text` lives through the call and `range` covers it; the
        // result is null or a string this function owns (the Copy rule).
        let found = unsafe {
            let found = DCSCopyTextDefinition(std::ptr::null(), text.as_concrete_TypeRef(), range);
            if found.is_null() {
                return None;
            }
            CFString::wrap_under_create_rule(found)
        };
        Some(found.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_that_is_no_word_has_no_definition() {
        assert_eq!(system_definition("zzqxvkj"), None);
        assert_eq!(system_definition(""), None);
        // What a real word gives depends on the machine's dictionaries.
        println!("house: {:?}", system_definition("house").map(|d| d.chars().take(200).collect::<String>()));
    }
}
