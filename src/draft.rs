//! Handing ZapFast a message to put in a chat's message box, through the same
//! `wa.me` link a browser would give it. Nothing here sends: the person does.

use anyhow::{Result, ensure};

/// ZapFast takes a request of 16 KiB at most, and escaping can triple a text.
const LONGEST: usize = 4000;

/// The digits of `text` if it is a whole number: a `+`, the country code and
/// the rest. Without the `+` a local number would be read as another country's.
pub fn new_number(text: &str) -> Option<String> {
    let rest = text.trim().strip_prefix('+')?;
    if !rest.chars().all(|c| c.is_ascii_digit() || " -()".contains(c)) {
        return None;
    }
    let digits: String = rest.chars().filter(char::is_ascii_digit).collect();
    // The lengths ZapFast takes.
    (6..=15).contains(&digits.len()).then_some(digits)
}

/// The link that opens `phone`'s chat with `text` typed in.
pub fn link(phone: &str, text: &str) -> Result<String> {
    ensure!(!text.trim().is_empty(), "There is no text to put in the chat");
    ensure!(text.len() <= LONGEST, "The text is over {LONGEST} bytes");
    let mut link = format!("https://wa.me/{phone}?text=");
    // Everything but letters and digits is escaped, so no byte of the text can
    // end the link, the argument or the request.
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() {
            link.push(char::from(byte));
        } else {
            link.push_str(&format!("%{byte:02X}"));
        }
    }
    Ok(link)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_number_needs_its_country_code() {
        assert_eq!(new_number("+1 (555) 000-0001"), Some("15550000001".into()));
        assert_eq!(new_number("5550000001"), None);
        assert_eq!(new_number("+Asha 15550000001"), None);
        assert_eq!(new_number("+12345"), None);
    }

    #[test]
    fn a_text_cannot_break_out_of_its_link() {
        assert_eq!(
            link("20123456789", "a b&c=\"d\"\n#+é").unwrap(),
            "https://wa.me/20123456789?text=a%20b%26c%3D%22d%22%0A%23%2B%C3%A9"
        );
        assert!(link("20123456789", "  ").is_err());
        assert!(link("20123456789", &"a".repeat(LONGEST + 1)).is_err());
    }
}
