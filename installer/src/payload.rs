//! What the installer puts in the game folder (build.rs).
//!
//! The stand-in DLL and native-host ASI DLL: on Windows, `truekeys.dll` and `truekeys.asi` shipped
//! beside the installer in the release zip (checked against the SHA-256 build.rs recorded), so the
//! exe has no program inside it: anti-virus scanners read an exe carrying another one as a dropper,
//! and a compressed one as obfuscated. On Linux they are inside the installer (deflated), so that
//! stays one file.

include!(concat!(env!("OUT_DIR"), "/payload.rs"));

/// The DLL's name beside the Windows installer.
#[cfg_attr(not(windows), allow(dead_code))]
pub const STANDIN_FILE: &str = "truekeys.dll";
/// The native-host ASI DLL's name beside the Windows installer.
#[cfg_attr(not(windows), allow(dead_code))]
pub const ASI_FILE: &str = "truekeys.asi";

/// The stand-in DLL, read (or inflated) on first use.
pub fn standin() -> Result<&'static [u8], String> {
    // A retry may use a different language or a newly extracted matching DLL.
    static DLL: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    if let Some(dll) = DLL.get() {
        return Ok(dll);
    }
    let dll = load_standin()?;
    Ok(DLL.get_or_init(|| dll))
}

/// The native-host ASI DLL, read (or inflated) on first use.
pub fn asi() -> Result<&'static [u8], String> {
    static DLL: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    if let Some(dll) = DLL.get() {
        return Ok(dll);
    }
    let dll = load_asi()?;
    Ok(DLL.get_or_init(|| dll))
}

#[cfg(windows)]
fn load_standin() -> Result<Vec<u8>, String> {
    load_beside(STANDIN_FILE, STANDIN_LEN, STANDIN_SHA256)
}

#[cfg(windows)]
fn load_asi() -> Result<Vec<u8>, String> {
    load_beside(ASI_FILE, ASI_LEN, ASI_SHA256)
}

#[cfg(windows)]
fn load_beside(file: &str, len: usize, sha256: &str) -> Result<Vec<u8>, String> {
    let exe = std::env::current_exe().map_err(|e| tr_format!("can't find the installer's own folder: {e}", e = e))?;
    let path = exe.with_file_name(file);
    let missing = || {
        tr_format!(
            "{STANDIN_FILE} isn't next to the installer ({}). Extract the whole release zip to a folder first, then run the installer from there",
            path.parent().map(|p| p.display().to_string()).unwrap_or_default(),
            STANDIN_FILE = file
        )
    };
    let dll = std::fs::read(&path).map_err(|_| missing())?;
    if dll.len() != len || crate::hash::bytes(&dll).map_err(|e| e.to_string())? != sha256 {
        return Err(tr_format!(
            "{STANDIN_FILE} next to the installer isn't the one from this release (damaged, or from another version). Download the release zip again and extract all of it",
            STANDIN_FILE = file
        ));
    }
    Ok(dll)
}

#[cfg(not(windows))]
fn load_standin() -> Result<Vec<u8>, String> {
    inflate(STANDIN_DEFLATED, STANDIN_LEN)
}

#[cfg(not(windows))]
fn load_asi() -> Result<Vec<u8>, String> {
    inflate(ASI_DEFLATED, ASI_LEN)
}

/// The stand-in DLL for PengVIn (a Linux host).
#[cfg(not(windows))]
pub fn pengvin() -> Result<Vec<u8>, String> {
    inflate(PENGVIN_DEFLATED, PENGVIN_LEN)
}

#[cfg(not(windows))]
fn inflate(deflated: &[u8], len: usize) -> Result<Vec<u8>, String> {
    miniz_oxide::inflate::decompress_to_vec_with_limit(deflated, len)
        .ok()
        .filter(|dll| dll.len() == len)
        .ok_or_else(|| "the truekeys DLL inside the installer is damaged".into())
}
