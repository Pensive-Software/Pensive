//! `file:` URIs for a worktree and the files in it.

use std::path::Path;

use anyhow::{Result, bail};

/// The URI of the folder at `path`, which must be absolute.
pub(crate) fn folder_uri(path: &Path) -> Result<String> {
    let Some(text) = path.to_str() else {
        bail!("{} isn't valid UTF-8", path.display());
    };
    let text = text.replace('\\', "/");
    // Windows' verbatim prefix, as `canonicalize` adds.
    let text = text.strip_prefix("//?/").unwrap_or(&text);
    let text = text.trim_end_matches('/');
    if !path.is_absolute() {
        bail!("{} isn't an absolute path", path.display());
    }
    // A Windows path starts with its drive letter, which a URI puts after a slash.
    let slash = if text.starts_with('/') { "" } else { "/" };
    Ok(format!("file://{slash}{}", encode(text)))
}

/// The URI of the file at `path`, relative to the folder at `root`.
pub(crate) fn file_uri(root: &str, path: &Path) -> Result<String> {
    let Some(text) = path.to_str() else {
        bail!("{} isn't valid UTF-8", path.display());
    };
    Ok(format!(
        "{}/{}",
        root.trim_end_matches('/'),
        encode(&text.replace('\\', "/"))
    ))
}

fn encode(path: &str) -> String {
    path.bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || b"/:@-._~".contains(&byte) {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

/// What two spellings of the same URI share. Servers spell a Windows drive letter in either
/// case and encode its colon or not, independently of how they were sent the URI.
pub(crate) fn key(uri: &str) -> String {
    let mut decoded = decode(uri);
    if let Some(rest) = decoded.strip_prefix("file:///")
        && rest.as_bytes().get(1) == Some(&b':')
        && rest.as_bytes()[0].is_ascii_alphabetic()
    {
        decoded = format!("file:///{}", rest[..1].to_ascii_lowercase() + &rest[1..]);
    }
    decoded
}

/// `text` with its percent escapes decoded. One that isn't an escape stays as it is.
pub(crate) fn decode(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut input = text.bytes();
    while let Some(byte) = input.next() {
        let hex = |digit: Option<u8>| (digit? as char).to_digit(16);
        if byte == b'%'
            && let (Some(high), Some(low)) = (hex(input.clone().next()), hex(input.clone().nth(1)))
        {
            bytes.push((high * 16 + low) as u8);
            input.nth(1);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_and_files_encode_once_and_match_however_a_server_spells_them() {
        let root = if cfg!(windows) {
            folder_uri(Path::new("C:\\Projects\\my app")).unwrap()
        } else {
            folder_uri(Path::new("/Projects/my app/")).unwrap()
        };
        let expected = if cfg!(windows) {
            "file:///C:/Projects/my%20app"
        } else {
            "file:///Projects/my%20app"
        };
        assert_eq!(root, expected);
        let file = file_uri(&root, Path::new("src/naïve #1.rs")).unwrap();
        assert_eq!(file, format!("{expected}/src/na%C3%AFve%20%231.rs"));
        assert!(folder_uri(Path::new("relative")).is_err());

        let sent = key("file:///C:/Projects/my%20app/src/main.rs");
        for spelling in [
            "file:///c:/Projects/my%20app/src/main.rs",
            "file:///c%3A/Projects/my%20app/src/main.rs",
            "file:///C%3a/Projects/my app/src/main.rs",
        ] {
            assert_eq!(key(spelling), sent, "{spelling}");
        }
        // Only the drive letter's case is loose.
        assert_ne!(key("file:///C:/projects/my%20app/src/main.rs"), sent);
        assert_ne!(
            key("file:///Workspace/main.rs"),
            key("file:///workspace/main.rs")
        );
    }
}
