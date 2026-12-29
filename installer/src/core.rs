//! What the installer does to a game folder, apart from the window: look at it, install, update,
//! uninstall. Every change is checked first and said in the log; files are written to a temporary
//! name and renamed into place.
//!
//! truekeys goes in as a stand-in for the game's FidelityFX loader DLL: the host loads the DLLs a
//! game ships beside its exe, so the exe stays as it is (hosts that know builds by the exe's hash
//! keep knowing it) and no host needs changing. The original DLL is kept under another name and
//! does its work as before (the stand-in passes every call on to it).
//!
//! PengVIn (a native Linux host) doesn't load that DLL while its FSR 4 is on, so for it a second
//! stand-in takes the place of `vcruntime140_1.dll`, and two of PengVIn's settings change
//! (pengvin.rs).
//!
//! VODKA (a larp-based host) has its own keyboard and mouse mode, switched off with one line of its
//! bindings file; `vodka = on` in truekeys.ini has the plug-in check the file VODKA uses (vodka.rs).

use crate::i18n::tr;
use std::fs;
use std::path::{Path, PathBuf};

use crate::hash;
use crate::ini;
use crate::payload;
use crate::pengvin;
use crate::app::files::read_checked;
use crate::vodka;

/// The supported build's exe (SHA-256).
pub const GAME_SHA256: &str = "e95020b2fa4a721db3df59fdecf75621730ac559d8835252f6c3b658d5a08993";
/// The DLL truekeys stands in for, and the game's own copy of it (SHA-256).
pub const LOADER: &str = "amd_fidelityfx_loader_xbox.dll";
pub const LOADER_ORIGINAL: &str = "amd_fidelityfx_loader_xbox_original.dll";
pub const LOADER_SHA256: &str = "431bdd2e26c0c8214fd7601140eb9fe6d8a249f5000539453a9a9b6a0b7c0ee8";
/// The same for PengVIn.
pub const RUNTIME: &str = "vcruntime140_1.dll";
pub const RUNTIME_ORIGINAL: &str = "vcruntime140_1_original.dll";
pub const RUNTIME_SHA256: &str = "0dbd6859f825ab8acab1fa25b6bd1a091d35ca2dbe3185c1187192f2d2ac8154";
pub const LIBRARY: &str = "input_icons_truekeys.gfx";
pub const INI: &str = "truekeys.ini";
pub const ASI: &str = "truekeys.asi";
/// Something only the truekeys runtime has (its DLL entry's export name).
const MARK: &[u8] = b"truekeys_dll_main";

/// Options for inspecting, installing or uninstalling truekeys.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub pengvin: Option<bool>,
    pub vodka: Option<bool>,
    pub pengvin_config: Option<PathBuf>,
    /// Native host `mods` folder (writes `<asi_mods>/truekeys.asi` and leaves the game's
    /// FidelityFX loader untouched).
    pub asi_mods: Option<PathBuf>,
}

pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    hash::file(path)
}

/// The FidelityFX loader slot in a folder.
#[derive(Clone, Debug, PartialEq)]
pub enum Loader {
    /// No file of that name.
    Missing,
    /// The game's own DLL.
    Original,
    /// truekeys; `current`: this installer's version.
    Truekeys { current: bool },
    /// Something else (another mod's file?): left alone.
    Unknown,
}

/// What a folder holds.
#[derive(Clone, Debug)]
pub struct Status {
    /// The supported game exe, if one is there.
    pub game: Option<PathBuf>,
    pub loader: Loader,
    /// A current DLL can be paired with an old or missing library after a failed update.
    pub icons_current: bool,
    /// The game's own DLL kept under its other name.
    pub original_kept: bool,
    /// Native host ASI slot (`<asi_mods>/truekeys.asi`), when inspected with `Options::asi_mods`.
    pub asi: Option<Loader>,
    /// PengVIn's slot, and the game's own DLL of it kept under its other name.
    pub runtime: Loader,
    pub runtime_kept: bool,
    /// Exes an older truekeys (the patcher) made: no longer needed.
    pub patched_copies: Vec<PathBuf>,
    /// truekeys.ini says the game runs under VODKA (`vodka = on`).
    pub vodka: bool,
    /// The icon library, bindings and backups, logs, dev tools' dumps and temporary files.
    pub files: Vec<PathBuf>,
}

impl Status {
    /// True when the classic FidelityFX stand-in DLL is in the game folder.
    pub fn standin_installed(&self) -> bool {
        matches!(self.loader, Loader::Truekeys { .. })
    }

    pub fn installed(&self) -> bool {
        if let Some(asi) = &self.asi {
            return matches!(asi, Loader::Truekeys { .. });
        }
        self.standin_installed()
    }

    pub fn up_to_date(&self) -> bool {
        if let Some(asi) = &self.asi {
            return *asi == Loader::Truekeys { current: true }
                && self.icons_current
                && !self.standin_installed()
                && !self.original_kept;
        }
        // The Windows installer has no PengVIn DLL to compare or update.
        self.loader == Loader::Truekeys { current: true } && self.icons_current
            && (cfg!(windows) || !matches!(self.runtime, Loader::Truekeys { current: false }))
    }

    /// Set up for PengVIn.
    pub fn pengvin(&self) -> bool {
        matches!(self.runtime, Loader::Truekeys { .. })
    }

    /// Anything of truekeys' here for Uninstall to take away or put back.
    pub fn anything(&self) -> bool {
        self.standin_installed()
            || matches!(self.asi, Some(Loader::Truekeys { .. }))
            || self.pengvin()
            || (self.loader == Loader::Missing && self.original_kept)
            || (self.runtime == Loader::Missing && self.runtime_kept)
            || !self.patched_copies.is_empty()
            || !self.files.is_empty()
    }
}

/// A file only truekeys makes: `truekeys.ini` (and its `.before-<n>` backups), `truekeys.log`,
/// `truekeys-run<n>.log`, the dev tools' `truekeys-*.txt` / `.tsv` dumps, the icon library, and
/// the temporary files of the installer (`*.truekeys-tmp`) and the runtime (`*.tmp` of those).
fn truekeys_file(name: &str) -> bool {
    fn numbered(name: &str, prefix: &str, suffix: &str) -> bool {
        name.strip_prefix(prefix)
            .and_then(|rest| rest.strip_suffix(suffix))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    }

    // Someone may have unpacked the installer here, or kept their own named copies.
    let n = name.to_ascii_lowercase();
    if matches!(
        n.as_str(),
        LIBRARY
            | "truekeys.truekeys-tmp"
            | "input_icons_truekeys.truekeys-tmp"
            | "amd_fidelityfx_loader_xbox.truekeys-tmp"
            | "vcruntime140_1.truekeys-tmp"
            | "bindings.ini.truekeys-tmp"
    ) || numbered(&n, "truekeys.ini.before-", "")
    {
        return true;
    }
    let n = n.strip_suffix(".tmp").unwrap_or(&n);
    matches!(n, INI | "truekeys.log" | "truekeys-status.txt" | "truekeys-bindings-dump.tsv")
        || numbered(n, "truekeys-run", ".log")
        || ["truekeys-dump-", "truekeys-names-", "truekeys-timeline-", "truekeys-menu-tree-"]
            .iter()
            .any(|prefix| numbered(n, prefix, ".txt"))
}

/// The DLL in a slot, against the game's own (`original`) and this installer's (`len`, `sha256`).
fn loader_kind(path: &Path, original: &str, len: usize, sha256: &str) -> std::io::Result<Loader> {
    if !path.is_file() {
        return Ok(Loader::Missing);
    }
    let bytes = fs::read(path)?;
    if bytes.windows(MARK.len()).any(|w| w == MARK) {
        return Ok(Loader::Truekeys { current: bytes.len() == len && hash::bytes(&bytes)? == sha256 });
    }
    Ok(if hash::bytes(&bytes)? == original { Loader::Original } else { Loader::Unknown })
}

fn fidelityfx_slot(dir: &Path) -> std::io::Result<Loader> {
    loader_kind(&dir.join(LOADER), LOADER_SHA256, payload::STANDIN_LEN, payload::STANDIN_SHA256)
}

fn asi_slot(mods_dir: &Path) -> std::io::Result<Loader> {
    let path = mods_dir.join(ASI);
    if path.symlink_metadata().is_ok() && !path.is_file() {
        return Ok(Loader::Unknown);
    }
    loader_kind(&path, "", payload::ASI_LEN, payload::ASI_SHA256)
}

/// Trims surrounding whitespace and expands `%VAR%` environment-variable references when defined.
pub fn resolve_asi_mods(raw: &Path) -> PathBuf {
    let Some(s) = raw.to_str() else {
        return raw.to_path_buf();
    };
    let mut rest = s.trim();
    let mut out = std::ffi::OsString::with_capacity(rest.len());
    while let Some(start) = rest.find('%') {
        out.push(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(rel_end) = after.find('%') else {
            out.push(&rest[start..]);
            rest = "";
            break;
        };
        let var_name = &after[..rel_end];
        if !var_name.is_empty() {
            if let Some(val) = std::env::var_os(var_name) {
                out.push(val);
                rest = &after[rel_end + 1..];
                continue;
            }
        }
        out.push("%");
        rest = after;
    }
    out.push(rest);
    PathBuf::from(out)
}

fn check_asi_mods_name(mods_dir: &Path) -> std::io::Result<()> {
    if mods_dir.as_os_str().is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            tr("mods folder path is empty"),
        ));
    }
    if mods_dir.extension().is_some_and(|e| e.eq_ignore_ascii_case("asi")) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            tr_format!("mods path {} looks like an .asi file; pick the host's mods folder instead", mods_dir.display()),
        ));
    }
    if mods_dir.exists() && !mods_dir.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            tr_format!("mods path {} is a file, not a folder", mods_dir.display()),
        ));
    }
    Ok(())
}

fn validate_asi_mods(mods_dir: &Path) -> std::io::Result<()> {
    check_asi_mods_name(mods_dir)?;
    if mods_dir.is_dir() {
        return Ok(());
    }
    let parent_ok = match mods_dir.parent() {
        Some(p) if p.as_os_str().is_empty() => Path::new(".").is_dir(),
        Some(p) => p.is_dir(),
        None => false,
    };
    if !parent_ok {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            tr_format!("parent folder of {} does not exist", mods_dir.display()),
        ));
    }
    Ok(())
}

/// Validates and inspects a native host `mods` folder (`<mods>/truekeys.asi`).
pub fn inspect_asi_slot(raw_mods_dir: &Path) -> std::io::Result<Loader> {
    let mods_dir = resolve_asi_mods(raw_mods_dir);
    validate_asi_mods(&mods_dir)?;
    if mods_dir.is_dir() {
        asi_slot(&mods_dir)
    } else {
        Ok(Loader::Missing)
    }
}

fn runtime_slot(dir: &Path) -> std::io::Result<Loader> {
    #[cfg(windows)]
    let (len, sha256) = (0, ""); // Not in the Windows installer.
    #[cfg(not(windows))]
    let (len, sha256) = (payload::PENGVIN_LEN, payload::PENGVIN_SHA256);
    loader_kind(&dir.join(RUNTIME), RUNTIME_SHA256, len, sha256)
}

fn current_icons(path: &Path) -> bool {
    use std::io::Read;
    let limit = payload::LIBRARY.len() as u64 + 1;
    let mut bytes = Vec::new();
    path.is_file() && fs::File::open(path).and_then(|f| f.take(limit).read_to_end(&mut bytes)).is_ok() && bytes == payload::LIBRARY
}

/// The old patcher named its output <game>_truekeys.exe. Backups and other
/// programs can have the same suffix. Only claim the layout it actually wrote:
/// the supported image with the entry point in a final, complete .tkeys section.
fn legacy_copy(path: &Path) -> std::io::Result<bool> {
    use std::io::Read;
    if !path.symlink_metadata()?.is_file() {
        return Ok(false);
    }
    let file = fs::File::open(path)?;
    let len = file.metadata()?.len();
    let mut header = Vec::new();
    file.take(64 * 1024).read_to_end(&mut header)?;
    Ok(legacy_header(&header, len))
}

fn legacy_header(header: &[u8], len: u64) -> bool {
    // Bound the reads to the PE headers. Never search the executable for a string.
    if !header.starts_with(b"MZ") || header.len() < 64 {
        return false;
    }
    let offset = u32::from_le_bytes(header[60..64].try_into().unwrap()) as usize;
    let Some(pe) = header.get(offset..) else { return false };
    if pe.len() < 44 || !pe.starts_with(b"PE\0\0\x64\x86") || pe[24..26] != [0x0b, 0x02] {
        return false;
    }
    let count = u16::from_le_bytes([pe[6], pe[7]]) as usize;
    let optional = u16::from_le_bytes([pe[20], pe[21]]) as usize;
    let end = 24 + optional + count * 40;
    if !(2..=96).contains(&count) || optional < 20 || end > pe.len() {
        return false;
    }
    let last = &pe[end - 40..end];
    let word = |i| u32::from_le_bytes(last[i..i + 4].try_into().unwrap()) as u64;
    let (size, stored, start) = (word(8), word(16), word(20));
    // The patcher preserves the build timestamp (see runtime/standin.rs)
    // and pads the new section to the end of the file.
    pe[8..12] == 0x6AF7_83D4u32.to_le_bytes()
        && &last[..8] == b".tkeys\0\0"
        && last[12..16] == pe[40..44] && word(12) != 0
        && size > 4096 && size <= stored
        && start >= (offset + end) as u64 && start + stored == len
}

/// Looks at `dir`: the game exe (by hash), the loader slot, what an older truekeys left.
pub fn inspect(dir: &Path) -> std::io::Result<Status> {
    let mut exes: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")))
        .collect();
    let mut files: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && truekeys_file(&file_name(p)))
        .collect();
    files.sort();
    exes.sort();
    let mut patched_copies = Vec::new();
    let mut game = None;
    for exe in exes {
        if exe.file_stem().is_some_and(|s| s.to_string_lossy().to_ascii_lowercase().ends_with("_truekeys")) {
            // Continue to skip hashing these large copies. Leave unreadable candidates alone.
            if legacy_copy(&exe).unwrap_or(false) {
                patched_copies.push(exe);
            }
        } else if game.is_none() && sha256_file(&exe)? == GAME_SHA256 {
            game = Some(exe);
        }
    }
    let loader = fidelityfx_slot(dir)?;
    let icons_current = current_icons(&dir.join(LIBRARY));
    Ok(Status {
        game,
        loader,
        icons_current,
        original_kept: dir.join(LOADER_ORIGINAL).is_file()
            && sha256_file(&dir.join(LOADER_ORIGINAL)).is_ok_and(|h| h == LOADER_SHA256),
        asi: None,
        runtime: runtime_slot(dir)?,
        runtime_kept: dir.join(RUNTIME_ORIGINAL).is_file()
            && sha256_file(&dir.join(RUNTIME_ORIGINAL)).is_ok_and(|h| h == RUNTIME_SHA256),
        patched_copies,
        vodka: read_checked(&dir.join(INI)).is_ok_and(|t| vodka::ini_on(&t)),
        files,
    })
}

/// Looks at `dir` and, when `options.asi_mods` is set, also validates the host `mods` folder and
/// checks `<asi_mods>/truekeys.asi`.
pub fn inspect_with_options(dir: &Path, options: &Options) -> std::io::Result<Status> {
    let mut st = inspect(dir)?;
    if let Some(mods_dir) = options.asi_mods.as_deref() {
        st.asi = Some(inspect_asi_slot(mods_dir)?);
    }
    Ok(st)
}

/// Writes `bytes` to `path` through a temporary file in the same folder.
fn write_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_staged(path, &path.with_extension("truekeys-tmp"), bytes)
}

pub(crate) fn write_staged(path: &Path, tmp: &Path, bytes: &[u8]) -> std::io::Result<()> {
    stage_file(path, tmp, bytes).map_err(|(_, e)| e)
}

enum WriteStep { Create, Write, Replace }

fn stage_file(path: &Path, tmp: &Path, bytes: &[u8]) -> Result<(), (WriteStep, std::io::Error)> {
    use std::io::Write;
    // Do not truncate another writer's staging file or remove it on failure.
    let mut file = fs::File::create_new(tmp).map_err(|e| (WriteStep::Create, e))?;
    let result = file.write_all(bytes).map_err(|e| (WriteStep::Write, e));
    drop(file);
    result.and_then(|()| fs::rename(tmp, path).map_err(|e| (WriteStep::Replace, e))).inspect_err(|_| {
        let _ = fs::remove_file(tmp);
    })
}

/// Claim the backup name as we open it. Another installer can be saving here too.
fn backup_ini(path: &Path) -> std::io::Result<PathBuf> {
    use std::io::ErrorKind;
    let source = fs::File::open(path)?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        options.mode(source.metadata()?.permissions().mode() & 0o777);
    }
    let mut n = 1u64;
    loop {
        let backup = path.with_file_name(format!("{INI}.before-{n}"));
        match options.open(&backup) {
            Ok(file) => {
                finish_backup(source, file, &backup)?;
                return Ok(backup);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            // Windows may report access denied for an existing directory.
            Err(e) if e.kind() == ErrorKind::PermissionDenied && backup.symlink_metadata().is_ok() => {}
            Err(e) => return Err(e),
        }
        n += 1;
    }
}

/// Puts the stand-in for PengVIn in, and switches PengVIn's own keyboard mode off.
#[cfg(not(windows))]
fn install_pengvin(dir: &Path, st: &Status, config: Option<&Path>, log: &mut Vec<String>) -> Result<(), String> {
    let (slot, original) = (dir.join(RUNTIME), dir.join(RUNTIME_ORIGINAL));
    let dll = payload::pengvin()?;
    match st.runtime {
        Loader::Original => {
            fs::rename(&slot, &original).map_err(|e| tr_format!("keeping the game's {RUNTIME}: {e}", RUNTIME = RUNTIME, e = e))?;
            log.push(tr_format!("PengVIn: kept the game's {RUNTIME} as {RUNTIME_ORIGINAL}", RUNTIME = RUNTIME, RUNTIME_ORIGINAL = RUNTIME_ORIGINAL));
        }
        Loader::Truekeys { .. } | Loader::Missing if st.runtime_kept => {}
        _ => {
            return Err(tr_format!(
                "PengVIn: the {RUNTIME} here isn't the game's own, so it was left alone and truekeys won't start on PengVIn (other hosts are fine). Restore the game's files (verify / reinstall) and install again",
                RUNTIME = RUNTIME
            ));
        }
    }
    if let Err(e) = write_file(&slot, &dll) {
        // Never leave the game without the DLL.
        if !slot.exists() {
            let _ = fs::rename(&original, &slot);
        }
        return Err(tr_format!("writing truekeys for PengVIn: {e}", e = e));
    }
    log.push(tr_format!("PengVIn: truekeys is in ({RUNTIME})", RUNTIME = RUNTIME));
    match config {
        Some(c) => pengvin::switch_off(c, log),
        None => Err(tr("PengVIn: no home folder to find its config.toml in; put keyboard_mouse = false under [input] there by hand").into()),
    }
}

fn check_runtime_backup(st: &Status) -> Result<(), String> {
    if st.pengvin() && !st.runtime_kept {
        return Err(tr_format!(
            "the game's own {RUNTIME} isn't here as {RUNTIME_ORIGINAL}; truekeys' stays so the game keeps a working file. Restore the game's files (verify / reinstall) instead",
            RUNTIME = RUNTIME, RUNTIME_ORIGINAL = RUNTIME_ORIGINAL
        ));
    }
    Ok(())
}

/// Takes the stand-in for PengVIn out again and puts PengVIn's settings back. If it was never put
/// in here, PengVIn's settings aren't even read.
fn uninstall_pengvin(dir: &Path, st: &Status, config: Option<&Path>, log: &mut Vec<String>) -> Result<(), String> {
    if !st.pengvin() && !st.runtime_kept {
        return Ok(());
    }
    check_runtime_backup(st)?;
    // After the rename there may be no evidence of a PengVIn install on retry.
    if let Some(path) = config {
        pengvin::switch_back(path, log)?;
    }
    let (slot, original) = (dir.join(RUNTIME), dir.join(RUNTIME_ORIGINAL));
    if st.pengvin() || (st.runtime == Loader::Missing && st.runtime_kept) {
        // Over ours in one step.
        fs::rename(&original, &slot).map_err(|e| tr_format!("putting the game's {RUNTIME} back: {e}", RUNTIME = RUNTIME, e = e))?;
        log.push(tr_format!("PengVIn: removed truekeys; the game's {RUNTIME} is back", RUNTIME = RUNTIME));
    }
    Ok(())
}

/// Keep the original in place until the atomic replacement succeeds. Never
/// overwrite a different DLL in the backup slot, even after an interrupted install.
fn keep_loader(loader: &Path, original: &Path) -> std::io::Result<()> {
    finish_backup(fs::File::open(loader)?, fs::File::create_new(original)?, original)
}

fn finish_backup(mut source: fs::File, mut backup: fs::File, original: &Path) -> std::io::Result<()> {
    let result = std::io::copy(&mut source, &mut backup).and_then(|_| backup.sync_all());
    drop(backup);
    if result.is_err() {
        let _ = fs::remove_file(original);
    }
    result
}

/// The caller has identified the supported game and checked both DLLs.
fn install_loader(dir: &Path, st: &Status, standin: &[u8], log: &mut Vec<String>) -> Result<(), String> {
    let loader = dir.join(LOADER);
    let original = dir.join(LOADER_ORIGINAL);
    match st.loader {
        Loader::Original => {
            if !st.original_kept {
                keep_loader(&loader, &original).map_err(|e| tr_format!("keeping the game's FidelityFX loader as {}: {e}", original.display(), e = e))?;
            }
            log.push(tr_format!("kept the game's {LOADER} as {LOADER_ORIGINAL}", LOADER = LOADER, LOADER_ORIGINAL = LOADER_ORIGINAL));
        }
        Loader::Truekeys { .. } | Loader::Missing => {
            if !st.original_kept {
                return Err(tr_format!(
                    "the game's own {LOADER} is missing (not here, not as {LOADER_ORIGINAL}); restore the game's files (verify / reinstall) and try again",
                    LOADER = LOADER, LOADER_ORIGINAL = LOADER_ORIGINAL
                ));
            }
        }
        Loader::Unknown => {
            return Err(tr_format!(
                "{LOADER} here is neither the game's own nor truekeys (another mod?); left alone. Put the game's own file back to install",
                LOADER = LOADER
            ));
        }
    }
    let tmp = loader.with_extension("truekeys-tmp");
    stage_file(&loader, &tmp, standin).map_err(|(step, e)| loader_error(&loader, &tmp, step, e))
}

fn loader_error(loader: &Path, tmp: &Path, step: WriteStep, e: std::io::Error) -> String {
    stage_error(loader, tmp, LOADER, step, e)
}

fn stage_error(target: &Path, tmp: &Path, name: &str, step: WriteStep, e: std::io::Error) -> String {
    let mut message = if cfg!(windows) {
        match step {
            WriteStep::Create => tr_format!("creating temporary file {} for {LOADER}: {e}", tmp.display(), LOADER = name, e = e),
            WriteStep::Write => tr_format!("writing temporary file {} for {LOADER}: {e}", tmp.display(), LOADER = name, e = e),
            WriteStep::Replace => tr_format!("moving the temporary file to {}: {e}", target.display(), e = e),
        }
    } else {
        tr_format!("writing truekeys to {}: {e}", target.display(), e = e)
    };
    if e.kind() == std::io::ErrorKind::PermissionDenied || (cfg!(windows) && e.raw_os_error() == Some(32)) {
        message.push_str(tr(". Close the game and check write access to the folder and DLL."));
    }
    message
}

/// The installer may replace both settings files. Check them before changing any DLLs,
/// then read again at the point of use to pick up subsequent edits.
fn check_settings(dir: &Path, vodka_on: Option<bool>) -> Result<(), String> {
    let path = dir.join(INI);
    match read_checked(&path) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(tr_format!("reading {}: {e}", path.display(), e = e)),
    }
    if let Some(on) = vodka_on {
        vodka::check_in(dir, on)?;
    }
    Ok(())
}

/// Leave the host option enabled until a pending restore succeeds. Otherwise
/// the next update sees vodka = off and silently skips the restore.
fn configure_vodka(dir: &Path, on: bool, log: &mut Vec<String>) -> Result<(), String> {
    let path = dir.join(INI);
    let user = read_checked(&path).map_err(|e| format!("{}: {e}", tr("reading truekeys.ini")))?;
    if !on {
        vodka::switch_back_in(dir, log)?;
    }
    if vodka::ini_on(&user) != on {
        let set = vodka::set_ini(&user, on);
        write_file(&path, set.as_bytes()).map_err(|e| format!("{}: {e}", tr("writing truekeys.ini")))?;
    }
    if on {
        vodka::switch_off_in(dir, log)?;
        log.push(tr_format!("VODKA: set up ({INI}: vodka = on)", INI = INI));
    } else {
        log.push(tr_format!("VODKA: no longer set up ({INI}: vodka = off)", INI = INI));
    }
    Ok(())
}

/// Installs (or updates) truekeys into `dir`; `on_pengvin`: for PengVIn too (`config`: its
/// settings file), or not, and then that part is taken out if it was there; `None` leaves it as the
/// folder has it. `on_vodka`: the same for VODKA. `log` gets a line per step.
#[allow(dead_code)]
pub fn install(dir: &Path, on_pengvin: Option<bool>, on_vodka: Option<bool>, config: Option<&Path>, log: &mut Vec<String>) -> Result<(), String> {
    let options = Options {
        pengvin: on_pengvin,
        vodka: on_vodka,
        pengvin_config: config.map(Path::to_path_buf),
        asi_mods: None,
    };
    install_with_options(dir, &options, log)
}

/// Installs (or updates) truekeys using `options`. When `options.asi_mods` is `Some(mods_dir)`,
/// writes `<mods_dir>/truekeys.asi` and keeps the game's original FidelityFX loader intact
/// (restoring it if a previous classic stand-in install left `amd_fidelityfx_loader_xbox_original.dll`).
pub fn install_with_options(dir: &Path, options: &Options, log: &mut Vec<String>) -> Result<(), String> {
    let err = |what: &str, e: std::io::Error| format!("{what}: {e}");
    let st = inspect_with_options(dir, options).map_err(|e| err(tr("reading the folder"), e))?;
    install_checked(dir, &st, options, log)
}

fn install_checked(dir: &Path, st: &Status, options: &Options, log: &mut Vec<String>) -> Result<(), String> {
    let err = |what: &str, e: std::io::Error| format!("{what}: {e}");
    let Some(game) = &st.game else {
        return Err(tr("no supported game exe in this folder (truekeys supports one build; see the README)").into());
    };
    let vodka_on = options.vodka.unwrap_or(st.vodka);
    if let Some(raw_mods_dir) = options.asi_mods.as_deref() {
        let mods_dir = resolve_asi_mods(raw_mods_dir);
        validate_asi_mods(&mods_dir).map_err(|e| e.to_string())?;
        // Before anything in either folder changes: verify the ASI payload, settings and slots.
        let asi = payload::asi()?;
        check_settings(dir, (vodka_on || st.vodka).then_some(vodka_on))?;
        let asi_state = st.asi.as_ref().unwrap_or(&Loader::Missing);
        if *asi_state == Loader::Unknown {
            return Err(tr_format!(
                "{ASI} in {} isn't truekeys (another mod?); left alone. Remove or rename it first",
                mods_dir.display(),
                ASI = ASI
            ));
        }
        if st.standin_installed() && !st.original_kept {
            return Err(tr_format!(
                "the game's own {LOADER} is missing (not here, not as {LOADER_ORIGINAL}); restore the game's files (verify / reinstall) and try again",
                LOADER = LOADER,
                LOADER_ORIGINAL = LOADER_ORIGINAL
            ));
        }
        log.push(tr_format!("game: {} (supported build)", file_name(game)));
        if !mods_dir.is_dir() {
            fs::create_dir_all(&mods_dir).map_err(|e| tr_format!("creating {}: {e}", mods_dir.display(), e = e))?;
        }
        let asi_path = mods_dir.join(ASI);
        let tmp = asi_path.with_extension("truekeys-tmp");
        stage_file(&asi_path, &tmp, asi).map_err(|(step, e)| stage_error(&asi_path, &tmp, ASI, step, e))?;
        log.push(format!(
            "{} truekeys ({})",
            match asi_state {
                Loader::Truekeys { .. } if st.up_to_date() => tr("reinstalled"),
                Loader::Truekeys { .. } => tr("updated"),
                _ => tr("installed"),
            },
            asi_path.display()
        ));
        if st.original_kept {
            match st.loader {
                Loader::Truekeys { .. } | Loader::Missing => {
                    fs::rename(dir.join(LOADER_ORIGINAL), dir.join(LOADER))
                        .map_err(|e| err(tr("putting the game's FidelityFX loader back"), e))?;
                    log.push(tr_format!(
                        "restored the game's {LOADER} from {LOADER_ORIGINAL}",
                        LOADER = LOADER,
                        LOADER_ORIGINAL = LOADER_ORIGINAL
                    ));
                }
                Loader::Original => {
                    fs::remove_file(dir.join(LOADER_ORIGINAL))
                        .map_err(|e| tr_format!("removing {}: {e}", LOADER_ORIGINAL, e = e))?;
                    log.push(tr_format!(
                        "removed leftover {LOADER_ORIGINAL}",
                        LOADER_ORIGINAL = LOADER_ORIGINAL
                    ));
                }
                Loader::Unknown => {}
            }
        }
    } else {
        // Before anything in the folder changes: the DLL to put in (on Windows, the file beside the installer).
        let standin = payload::standin()?;
        check_settings(dir, (vodka_on || st.vodka).then_some(vodka_on))?;
        log.push(tr_format!("game: {} (supported build)", file_name(game)));
        install_loader(dir, st, standin, log)?;
        log.push(format!(
            "{} truekeys ({LOADER})",
            match st.loader {
                Loader::Truekeys { .. } if st.up_to_date() => tr("reinstalled"),
                Loader::Truekeys { .. } => tr("updated"),
                _ => tr("installed"),
            }
        ));
    }
    write_file(&dir.join(LIBRARY), payload::LIBRARY).map_err(|e| err(tr("writing the icon library"), e))?;
    log.push(tr_format!("wrote the key icons ({LIBRARY})", LIBRARY = LIBRARY));
    let ini_path = dir.join(INI);
    if !ini_path.is_file() {
        write_file(&ini_path, payload::INI.as_bytes()).map_err(|e| err(tr("writing truekeys.ini"), e))?;
        log.push(tr_format!("wrote the default bindings ({INI})", INI = INI));
    } else {
        let user = read_checked(&ini_path).map_err(|e| err(tr("reading truekeys.ini"), e))?;
        match ini::upgrade(&user, payload::INI, payload::PREVIOUS_INIS) {
            ini::Outcome::Current => log.push(tr_format!("{INI}: up to date", INI = INI)),
            ini::Outcome::Upgraded { text, from, kept } => {
                let backup = backup_ini(&ini_path).map_err(|e| err(tr("saving the old truekeys.ini"), e))?;
                write_file(&ini_path, text.as_bytes()).map_err(|e| err(tr("writing truekeys.ini"), e))?;
                let n: usize = kept.iter().map(|(_, k)| k.len()).sum();
                let yours = if n == 0 { tr("no changes of yours to keep").to_string() } else { tr_format!("kept your changes to {n} key(s)", n = n) };
                log.push(tr_format!(
                    "{INI}: brought up to the new defaults (it started from {from}); {yours}; the old file is {}",
                    file_name(&backup),
                    INI = INI, from = from, yours = yours
                ));
                for (section, keys) in kept {
                    log.push(format!("    [{section}] {}", keys.join(" ")));
                }
            }
        }
    }
    for p in &st.patched_copies {
        log.push(tr_format!(
            "{} is an older truekeys install (a patched copy of the game); it isn't needed any more: start {} the usual way. Uninstall removes it",
            file_name(p),
            file_name(game)
        ));
    }
    // VODKA: after the bindings file is there and upgraded (the option is one of its lines).
    if vodka_on || st.vodka {
        configure_vodka(dir, vodka_on, log)?;
    } else if options.vodka == Some(false) {
        // Older versions could clear the option before restoring the profile.
        vodka::retry_restore_in(dir, log)?;
    }
    #[cfg(not(windows))]
    if options.asi_mods.is_none() {
        let config = options.pengvin_config.as_deref();
        if options.pengvin.unwrap_or(st.pengvin()) {
            install_pengvin(dir, st, config, log)?;
        } else {
            uninstall_pengvin(dir, st, config, log)?;
        }
    }
    #[cfg(windows)]
    let _ = (&options.pengvin, &options.pengvin_config);
    log.push(tr_format!("done: start {} with your host as usual", file_name(game)));
    Ok(())
}

/// Removes truekeys from `dir`: the game's DLLs back (and PengVIn's settings), and every file
/// truekeys made gone: the icon library, truekeys.ini and its backups, the logs, dumps and older
/// patched copies. For an active VODKA installation, restore its profile before removing the
/// installation. Only clean up after the original libraries are back in place.
#[allow(dead_code)]
pub fn uninstall(dir: &Path, config: Option<&Path>, log: &mut Vec<String>) -> Result<(), String> {
    let options = Options {
        pengvin_config: config.map(Path::to_path_buf),
        ..Default::default()
    };
    uninstall_with_options(dir, &options, log)
}

/// Removes truekeys using `options`. When `options.asi_mods` is `Some(mods_dir)`, also removes
/// `<mods_dir>/truekeys.asi` if it belongs to truekeys.
pub fn uninstall_with_options(dir: &Path, options: &Options, log: &mut Vec<String>) -> Result<(), String> {
    let err = |what: &str, e: std::io::Error| format!("{what}: {e}");
    let mut st = inspect(dir).map_err(|e| err(tr("reading the folder"), e))?;
    let mut resolved = options.clone();
    if let Some(raw_mods_dir) = options.asi_mods.as_deref() {
        let mods_dir = resolve_asi_mods(raw_mods_dir);
        check_asi_mods_name(&mods_dir).map_err(|e| e.to_string())?;
        st.asi = Some(if mods_dir.is_dir() {
            asi_slot(&mods_dir).map_err(|e| err(tr("reading the folder"), e))?
        } else {
            Loader::Missing
        });
        resolved.asi_mods = Some(mods_dir);
    }
    uninstall_checked(dir, &st, &resolved, log)
}

fn uninstall_checked(dir: &Path, st: &Status, options: &Options, log: &mut Vec<String>) -> Result<(), String> {
    let err = |what: &str, e: std::io::Error| format!("{what}: {e}");
    // Check both originals before changing either library or a host profile.
    // A failed restore must leave the bindings and icon library for the next run.
    if st.standin_installed() && !st.original_kept {
        return Err(tr_format!(
            "the game's own {LOADER} isn't here as {LOADER_ORIGINAL}; truekeys stays so the game keeps a working file. Restore the game's files (verify / reinstall) instead",
            LOADER = LOADER, LOADER_ORIGINAL = LOADER_ORIGINAL
        ));
    }
    check_runtime_backup(st)?;
    if st.vodka {
        vodka::switch_back_in(dir, log)?;
    }
    let mut removed_runtime = false;
    if let Some(mods_dir) = options.asi_mods.as_deref() {
        let asi_path = mods_dir.join(ASI);
        match st.asi {
            Some(Loader::Truekeys { .. }) => {
                fs::remove_file(&asi_path)
                    .map_err(|e| err(&tr_format!("removing {} (is the game still running?)", asi_path.display()), e))?;
                log.push(tr_format!("removed {}", asi_path.display()));
                removed_runtime = true;
            }
            Some(Loader::Unknown) => {
                log.push(tr_format!("{} isn't truekeys; left alone", asi_path.display()));
            }
            _ => {}
        }
    }
    if (st.standin_installed() || st.loader == Loader::Missing) && st.original_kept {
        fs::rename(dir.join(LOADER_ORIGINAL), dir.join(LOADER))
            .map_err(|e| err(tr("putting the game's FidelityFX loader back"), e))?;
        log.push(tr_format!("removed truekeys; the game's {LOADER} is back", LOADER = LOADER));
    } else if st.loader == Loader::Original && st.original_kept {
        fs::remove_file(dir.join(LOADER_ORIGINAL))
            .map_err(|e| tr_format!("removing {}: {e}", LOADER_ORIGINAL, e = e))?;
        log.push(tr_format!("removed leftover {LOADER_ORIGINAL}", LOADER_ORIGINAL = LOADER_ORIGINAL));
    } else if !removed_runtime {
        log.push(tr("truekeys isn't installed here (the game's FidelityFX loader is as it was)").into());
    }
    uninstall_pengvin(dir, st, options.pengvin_config.as_deref(), log)?;
    let mut first: Option<String> = None;
    let mut fail = |e: String, log: &mut Vec<String>| {
        log.push(tr_format!("failed: {e}", e = e));
        first.get_or_insert(e);
    };
    // A previous installation may have lost truekeys.ini or its host setting.
    if !st.vodka {
        if let Err(e) = vodka::switch_back_in(dir, log) {
            fail(e, log);
        }
    }
    for p in st.patched_copies.iter().chain(&st.files) {
        // A host restore can take time. Check again before deleting an old executable.
        if st.patched_copies.contains(p) && !legacy_copy(p).unwrap_or(false) {
            continue;
        }
        match fs::remove_file(p) {
            Ok(()) if st.patched_copies.contains(p) => log.push(tr_format!("removed {} (an older truekeys install)", file_name(p))),
            Ok(()) => log.push(tr_format!("removed {}", file_name(p))),
            Err(e) => fail(
                err(&tr_format!("removing {} (is the game still running?)", file_name(p)), e),
                log,
            ),
        }
    }
    first.map_or(Ok(()), Err)
}

pub fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder with a fake "game": tests can't use the real exe, so they check the parts that
    /// don't need it (the game check itself is a hash comparison).
    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("truekeys-installer-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn standin_inflates_to_the_built_dll() {
        let dll = payload::standin().unwrap();
        assert_eq!(&dll[..2], b"MZ");
        assert!(dll.windows(MARK.len()).any(|w| w == MARK));
        let built = concat!(env!("CARGO_MANIFEST_DIR"), "/../target/standin/x86_64-pc-windows-msvc/release/truekeys_runtime.dll");
        assert_eq!(dll, fs::read(built).unwrap().as_slice());
    }

    #[test]
    fn preflight_only_checks_profiles_the_install_will_touch() {
        let d = folder("preflight");
        assert!(check_settings(&d, Some(true)).is_ok());
        let ini = d.join(INI);
        for bytes in [b"[foot]\nQ = \xff".to_vec(), b"[\0f\0o\0o\0t\0]\0".to_vec(), vec![b'#'; (4 << 20) + 1]] {
            fs::write(&ini, &bytes).unwrap();
            assert!(check_settings(&d, None).is_err());
            assert_eq!(fs::read(&ini).unwrap(), bytes);
        }
        fs::write(&ini, "[foot]\nQ = JUMP\n").unwrap();
        let profile = d.join(vodka::FILE);
        let wide: Vec<u8> = "Enabled = 1".encode_utf16().flat_map(u16::to_le_bytes).collect();
        fs::write(&profile, &wide).unwrap();
        assert!(check_settings(&d, None).is_ok());
        assert!(check_settings(&d, Some(true)).is_err());
        assert!(vodka::switch_off_in(&d, &mut vec![]).is_err());
        assert!(vodka::switch_back_in(&d, &mut vec![]).is_err());
        assert_eq!(fs::read(profile).unwrap(), wide);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn missing_originals_use_the_selected_language_and_keep_the_file_names() {
        use crate::i18n::{set, Language::*};
        let dir = folder("missing-originals-language");
        let mut status = inspect(&dir).unwrap();
        status.runtime = Loader::Truekeys { current: true };
        for (language, install, remove) in [
            (English, "is missing", "isn't here"),
            (SimplifiedChinese, "缺少原版", "未找到游戏原有"),
            (BrazilianPortuguese, "não foi possível localizar", "não há cópia"),
        ] {
            set(language);
            let err = install_loader(&dir, &status, &[], &mut vec![]).unwrap_err();
            assert!(err.contains(install) && err.contains(LOADER) && err.contains(LOADER_ORIGINAL), "{err}");
            let err = uninstall_pengvin(&dir, &status, None, &mut vec![]).unwrap_err();
            assert!(err.contains(remove) && err.contains(RUNTIME) && err.contains(RUNTIME_ORIGINAL), "{err}");
        }
        set(English);
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn no_game_no_install() {
        let d = folder("nogame");
        fs::write(d.join("other.exe"), b"not the game").unwrap();
        let mut log = Vec::new();
        assert!(install(&d, None, None, None, &mut log).unwrap_err().contains("no supported game"));
        assert!(!d.join(LOADER).exists());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_pengvin_install_needs_its_own_matching_runtime_on_linux() {
        let d = folder("pengvin-version");
        fs::write(d.join(LOADER), payload::standin().unwrap()).unwrap();
        fs::write(d.join(LIBRARY), payload::LIBRARY).unwrap();
        fs::write(d.join(RUNTIME), MARK).unwrap();
        let st = inspect(&d).unwrap();
        assert_eq!(st.runtime, Loader::Truekeys { current: false });
        assert_eq!(st.up_to_date(), cfg!(windows));
        #[cfg(not(windows))]
        {
            fs::write(d.join(RUNTIME), payload::pengvin().unwrap()).unwrap();
            assert!(inspect(&d).unwrap().up_to_date());
        }
        fs::write(d.join(RUNTIME), b"unrelated").unwrap();
        assert!(inspect(&d).unwrap().up_to_date());
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_current_loader_still_needs_its_matching_icon_library() {
        let d = folder("icons");
        fs::write(d.join(LOADER), payload::standin().unwrap()).unwrap();
        let check = |expected| {
            let st = inspect(&d).unwrap();
            assert!(st.installed());
            assert_eq!(st.up_to_date(), expected);
        };
        check(false);
        let icons = d.join(LIBRARY);
        fs::write(&icons, b"older library").unwrap();
        check(false);
        let mut different = payload::LIBRARY.to_vec();
        different[0] ^= 1;
        fs::write(&icons, &different).unwrap();
        check(false);
        assert_eq!(fs::read(&icons).unwrap(), different);
        let mut longer = payload::LIBRARY.to_vec();
        longer.push(0);
        fs::write(&icons, longer).unwrap();
        check(false);
        fs::write(&icons, payload::LIBRARY).unwrap();
        check(true);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn loader_kinds() {
        let d = folder("kinds");
        assert_eq!(fidelityfx_slot(&d).unwrap(), Loader::Missing);
        fs::write(d.join(LOADER), payload::standin().unwrap()).unwrap();
        assert_eq!(fidelityfx_slot(&d).unwrap(), Loader::Truekeys { current: true });
        let mut old = payload::standin().unwrap().to_vec();
        old.push(0);
        fs::write(d.join(LOADER), &old).unwrap();
        assert_eq!(fidelityfx_slot(&d).unwrap(), Loader::Truekeys { current: false });
        fs::write(d.join(LOADER), b"someone else's").unwrap();
        assert_eq!(fidelityfx_slot(&d).unwrap(), Loader::Unknown);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn never_truncate_or_remove_another_writers_temporary_file() {
        let d = folder("temp-collision");
        let path = d.join(INI);
        let tmp = path.with_extension("truekeys-tmp");
        fs::write(&path, b"original").unwrap();
        fs::write(&tmp, b"another writer").unwrap();
        assert_eq!(write_file(&path, b"replacement").unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&tmp).unwrap(), b"another writer");
        assert_eq!(fs::read(&path).unwrap(), b"original");
        fs::remove_file(&tmp).unwrap();
        write_file(&path, b"replacement").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"replacement");
        assert!(!tmp.exists());
        fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_busy_staging_file_is_not_reported_as_a_blocked_dll_replacement() {
        use crate::i18n::{set, Language::*};
        let d = folder("loader-stage-language");
        let dll = d.join(LOADER);
        let tmp = dll.with_extension("truekeys-tmp");
        fs::write(&dll, b"working").unwrap();
        fs::write(d.join(LOADER_ORIGINAL), b"game").unwrap();
        fs::write(&tmp, b"other installer").unwrap();
        let mut st = inspect(&d).unwrap();
        st.loader = Loader::Truekeys { current: false };
        st.original_kept = true;
        let error = fs::File::create_new(&tmp).unwrap_err().to_string();
        for (lang, create, write, replace) in [
            (English, "creating", "writing", "moving"),
            (SimplifiedChinese, "创建", "写入", "移动"),
            (BrazilianPortuguese, "criar", "gravar", "mover"),
        ] {
            set(lang);
            let msg = install_loader(&d, &st, b"update", &mut vec![]).unwrap_err();
            assert!(msg.contains(create) && msg.contains(tmp.to_str().unwrap()), "{msg}");
            assert!(msg.contains(LOADER) && msg.contains(&error), "{msg}");
            for (step, code, verb, path) in [(WriteStep::Write, 112, write, &tmp), (WriteStep::Replace, 32, replace, &dll)] {
                let message = loader_error(&dll, &tmp, step, std::io::Error::from_raw_os_error(code));
                assert!(message.contains(verb) && message.contains(path.to_str().unwrap()), "{message}");
                assert!(message.contains(&std::io::Error::from_raw_os_error(code).to_string()), "{message}");
            }
        }
        set(English);
        assert_eq!(fs::read(&tmp).unwrap(), b"other installer");
        assert_eq!(fs::read(&dll).unwrap(), b"working");
        assert_eq!(fs::read(d.join(LOADER_ORIGINAL)).unwrap(), b"game");
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn loader_write_failure_keeps_the_game_runnable() {
        let d = folder("loader-write-failed");
        let (slot, kept) = (d.join(LOADER), d.join(LOADER_ORIGINAL));
        fs::write(&slot, b"game").unwrap();
        let mut st = inspect(&d).unwrap();
        // Use a synthetic original after inspection, as in the PengVIn slot tests.
        st.loader = Loader::Original;
        let blocked = slot.with_extension("truekeys-tmp");
        fs::create_dir(&blocked).unwrap();
        let message = install_loader(&d, &st, b"new", &mut vec![]).unwrap_err();
        assert_eq!(fs::read(&slot).ok().as_deref(), Some(b"game".as_slice()), "{message}");
        assert!(message.contains(LOADER), "{message}");
        assert!(blocked.is_dir());
        fs::remove_dir(&blocked).unwrap();
        st.original_kept = kept.exists();
        install_loader(&d, &st, b"new", &mut vec![]).unwrap();
        assert_eq!(fs::read(&slot).unwrap(), b"new");
        assert_eq!(fs::read(&kept).unwrap(), b"game");
        fs::create_dir(&blocked).unwrap();
        st.loader = Loader::Truekeys { current: false };
        st.original_kept = true;
        assert!(install_loader(&d, &st, b"update", &mut vec![]).is_err());
        assert_eq!(fs::read(&slot).unwrap(), b"new");
        assert_eq!(fs::read(&kept).unwrap(), b"game");
        fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn loader_replace_failure_preserves_both_files() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = folder("loader-in-use");
        let (slot, kept) = (d.join(LOADER), d.join(LOADER_ORIGINAL));
        fs::write(&slot, b"game").unwrap();
        let mut st = inspect(&d).unwrap();
        st.loader = Loader::Original;
        // Permit reads but refuse deletion/replacement, as when a loader is in use.
        let lock = fs::OpenOptions::new().read(true).share_mode(1).open(&slot).unwrap();
        let message = install_loader(&d, &st, b"new", &mut vec![]).unwrap_err();
        drop(lock);
        assert!(message.contains(LOADER) && message.contains("Close the game") && message.contains("moving"), "{message}");
        assert_eq!(fs::read(&slot).unwrap(), b"game");
        assert_eq!(fs::read(&kept).unwrap(), b"game");
        assert!(!slot.with_extension("truekeys-tmp").exists());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn loader_does_not_replace_a_foreign_backup() {
        let d = folder("loader-foreign-backup");
        let (slot, kept) = (d.join(LOADER), d.join(LOADER_ORIGINAL));
        fs::write(&slot, b"game").unwrap();
        fs::write(&kept, b"other file").unwrap();
        let mut st = inspect(&d).unwrap();
        st.loader = Loader::Original;
        assert!(install_loader(&d, &st, b"new", &mut vec![]).is_err());
        assert_eq!(fs::read(&slot).unwrap(), b"game");
        assert_eq!(fs::read(&kept).unwrap(), b"other file");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn busy_vodka_restore_can_be_retried_from_update_or_uninstall() {
        for remove in [false, true] {
            let d = folder("vodka-retry");
            let ini = d.join(INI);
            let profile = d.join(vodka::FILE);
            let stage = d.join("bindings.ini.truekeys-tmp");
            let original = "Enabled = 1 # custom\r\nMoveUp = Z";
            let settings = "[options]\n  vodka = ON  # my host\r\n[foot]\nZ = JUMP";
            fs::write(&ini, settings).unwrap();
            fs::write(d.join(LIBRARY), b"icons").unwrap();
            fs::write(&profile, original).unwrap();
            configure_vodka(&d, true, &mut vec![]).unwrap();
            assert_eq!(fs::read_to_string(&ini).unwrap(), settings);
            let off = fs::read_to_string(&profile).unwrap();
            assert_ne!(off, original);
            fs::write(&stage, b"another writer").unwrap();
            let undo = || if remove {
                uninstall(&d, None, &mut vec![])
            } else {
                configure_vodka(&d, false, &mut vec![])
            };
            assert!(undo().is_err());
            assert_eq!(fs::read_to_string(&ini).unwrap(), settings);
            assert_eq!(fs::read_to_string(&profile).unwrap(), off);
            assert_eq!(fs::read(&stage).unwrap(), b"another writer");
            let st = inspect(&d).unwrap();
            assert!(st.anything() && st.vodka);
            fs::remove_file(&stage).unwrap();
            undo().unwrap();
            assert_eq!(fs::read_to_string(&profile).unwrap(), original);
            assert_eq!(ini.exists(), !remove);
            assert!(!inspect(&d).unwrap().vodka);
            fs::remove_dir_all(&d).unwrap();
        }
    }

    #[test]
    fn restore_pengvin_settings_before_removing_the_last_installation_marker() {
        let d = folder("pengvin-retry");
        let config = d.join("config.toml");
        fs::write(d.join(RUNTIME), MARK).unwrap();
        fs::write(d.join(RUNTIME_ORIGINAL), b"original").unwrap();
        let mut st = inspect(&d).unwrap();
        // Stand in for the verified original without shipping a game DLL.
        st.runtime_kept = true;
        let mut log = Vec::new();
        fs::create_dir(&config).unwrap();
        assert!(uninstall_pengvin(&d, &st, Some(&config), &mut log).is_err());
        assert_eq!(fs::read(d.join(RUNTIME)).unwrap(), MARK);
        assert!(d.join(RUNTIME_ORIGINAL).is_file());
        fs::remove_dir(&config).unwrap();
        let old = "[input]\nkeyboard_mouse = true\n[dev.rico]\nkey_prompts = true\n";
        fs::write(&config, pengvin::set(old).unwrap()).unwrap();
        uninstall_pengvin(&d, &st, Some(&config), &mut log).unwrap();
        assert_eq!(fs::read_to_string(&config).unwrap(), old);
        assert_eq!(fs::read(d.join(RUNTIME)).unwrap(), b"original");
        fs::remove_dir_all(&d).unwrap();
    }

    // Inert header fixture. No game data or executable code.
    fn old_copy() -> Vec<u8> {
        let mut image = vec![0; 512 + 8192];
        image[..2].copy_from_slice(b"MZ");
        image[60] = 128;
        let pe = &mut image[128..];
        pe[..8].copy_from_slice(b"PE\0\0\x64\x86\x02\0");
        pe[8..12].copy_from_slice(&0x6AF7_83D4u32.to_le_bytes());
        pe[20] = 240;
        pe[24..26].copy_from_slice(&[0x0b, 0x02]);
        pe[40..44].copy_from_slice(&0x3000u32.to_le_bytes());
        let last = &mut pe[24 + 240 + 40..];
        last[..8].copy_from_slice(b".tkeys\0\0");
        last[8..12].copy_from_slice(&8192u32.to_le_bytes());
        last[12..16].copy_from_slice(&0x3000u32.to_le_bytes());
        last[16..20].copy_from_slice(&8192u32.to_le_bytes());
        last[20..24].copy_from_slice(&512u32.to_le_bytes());
        image
    }

    #[test]
    fn uninstall_keeps_other_exes_with_the_legacy_suffix() {
        let d = folder("legacy-copies");
        let personal = d.join("backup_truekeys.exe");
        let other = d.join("custom.exe");
        let old = d.join("Game_TRUEKEYS.EXE");
        let image = old_copy();
        fs::write(&personal, b"my own .tkeys backup").unwrap();
        fs::write(&other, &image).unwrap();
        assert!(!inspect(&d).unwrap().anything());
        fs::write(&old, &image).unwrap();
        assert_eq!(inspect(&d).unwrap().patched_copies, [old.clone()]);
        uninstall(&d, None, &mut Vec::new()).unwrap();
        assert!(!old.exists());
        assert!(!inspect(&d).unwrap().anything());
        uninstall(&d, None, &mut Vec::new()).unwrap();
        assert_eq!(fs::read(personal).unwrap(), b"my own .tkeys backup");
        assert_eq!(fs::read(other).unwrap(), image);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn incomplete_or_unrelated_headers_are_not_legacy_copies() {
        let data = old_copy();
        let len = data.len() as u64;
        assert!(legacy_header(&data, len));
        for end in 0..472 {
            assert!(!legacy_header(&data[..end], len), "truncated at {end}");
        }
        assert!(!legacy_header(&data, len - 1));
        assert!(!legacy_header(&data, len + 1));
        // Offset, signature, section count, build, header size, magic, entry,
        // section name padding, size, address, raw size and file offset.
        for pos in [60, 63, 128, 134, 136, 148, 152, 168, 438, 441, 444, 448, 455] {
            let mut other = data.clone();
            other[pos] ^= 0xff;
            assert!(!legacy_header(&other, len), "change at {pos}");
        }
    }

    #[test]
    fn uninstall_refuses_without_the_original() {
        let d = folder("uninstall");
        fs::write(d.join(LOADER), payload::standin().unwrap()).unwrap();
        fs::write(d.join(LIBRARY), b"icons").unwrap();
        fs::write(d.join(INI), "[foot]\nW = JUMP\n").unwrap();
        fs::write(d.join("game_truekeys.exe"), old_copy()).unwrap();
        assert_eq!(inspect(&d).unwrap().patched_copies.len(), 1);
        // A stand-in "original" won't hash as the game's; uninstall refuses then.
        fs::write(d.join(LOADER_ORIGINAL), b"not the game's dll").unwrap();
        let mut log = Vec::new();
        assert!(uninstall(&d, None, &mut log).is_err());
        assert!(d.join(LOADER).exists(), "truekeys stays when the original is not the game's");
        assert_eq!(fs::read(d.join(INI)).unwrap(), b"[foot]\nW = JUMP\n");
        assert_eq!(fs::read(d.join(LIBRARY)).unwrap(), b"icons");
        assert!(d.join("game_truekeys.exe").exists());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn missing_original_keeps_settings_and_backups_until_a_retry() {
        let d = folder("uninstall-retry");
        let profile = "Enabled = 0  # truekeys; before: Enabled = 1\n";
        let keys = "[options]\nvodka = on\n";
        let backup = "truekeys.ini.before-2";
        for slot in [LOADER, RUNTIME] {
            fs::write(d.join(slot), MARK).unwrap();
            fs::write(d.join(backup), b"previous").unwrap();
            fs::write(d.join(INI), keys).unwrap();
            fs::write(d.join(vodka::FILE), profile).unwrap();
            assert!(uninstall(&d, None, &mut Vec::new()).is_err());
            assert_eq!(fs::read_to_string(d.join(vodka::FILE)).unwrap(), profile);
            assert_eq!(fs::read_to_string(d.join(INI)).unwrap(), keys);
            assert_eq!(fs::read(d.join(backup)).unwrap(), b"previous");
            fs::remove_file(d.join(slot)).unwrap();
            uninstall(&d, None, &mut Vec::new()).unwrap();
            assert_eq!(fs::read_to_string(d.join(vodka::FILE)).unwrap(), "Enabled = 1\n");
            assert!(!d.join(backup).exists() && !d.join(INI).exists());
        }
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn uninstall_leaves_nothing_of_truekeys() {
        let d = folder("uninstall-all");
        let ours = [
            LIBRARY,
            INI,
            "truekeys.ini.before-1",
            "truekeys.ini.before-2",
            "truekeys.log",
            "truekeys-run1.log",
            "truekeys-run12.log",
            "truekeys-dump-3.txt",
            "truekeys-names-3.txt",
            "truekeys-timeline-1.txt",
            "truekeys-menu-tree-2.txt",
            "truekeys-bindings-dump.tsv",
            "truekeys.log.tmp",
            "truekeys-status.txt",
            "truekeys-status.txt.tmp",
            "truekeys-menu-tree-12.txt.tmp",
            "truekeys-bindings-dump.tsv.tmp",
            "truekeys.ini.tmp",
            "truekeys.truekeys-tmp",
            "bindings.ini.truekeys-tmp",
            "vcruntime140_1.truekeys-tmp",
            "TrueKeys.INI",
            "input_icons_truekeys.truekeys-tmp",
            "amd_fidelityfx_loader_xbox.truekeys-tmp",
        ];
        let theirs = [
            "game_truekeys.exe",
            "game.exe",
            "input_icons.gfx",
            "settings.ini",
            "game.log",
            "amd_fidelityfx_loader_xbox.dll",
            "vcruntime140_1.dll",
            "truekeys.exe",
            "truekeys.dll",
            "TrueKeys-personal.ini",
            "truekeys.ini.before-notes",
            "truekeys-run.log",
            "truekeys-menu-tree-mine.txt",
            "input_icons_truekeys-backup.gfx",
            "unrelated.truekeys-tmp",
        ];
        for f in ours.iter().chain(&theirs) {
            fs::write(d.join(f), b"x").unwrap();
        }
        let st = inspect(&d).unwrap();
        assert!(st.anything());
        let mut log = Vec::new();
        // The DLL slots hold someone else's files here, so those are left; every file of ours goes.
        uninstall(&d, None, &mut log).unwrap();
        for f in ours {
            assert!(!d.join(f).exists(), "{f} left behind");
        }
        for f in theirs {
            assert_eq!(fs::read(d.join(f)).ok().as_deref(), Some(&b"x"[..]), "{f} removed or changed");
        }
        assert!(!inspect(&d).unwrap().anything());
        fs::remove_dir_all(&d).unwrap();
    }

    /// The game's own file isn't at hand in tests: the slot's state is given instead.
    #[cfg(not(windows))]
    #[test]
    fn pengvin_in_and_out() {
        let d = folder("pengvin-slot");
        let config = d.join("config/config.toml");
        let (slot, kept) = (d.join(RUNTIME), d.join(RUNTIME_ORIGINAL));
        let state = |runtime, runtime_kept| Status { game: None, loader: Loader::Missing, icons_current: false, original_kept: false, asi: None, runtime, runtime_kept, patched_copies: vec![], vodka: false, files: vec![] };
        let mut log = Vec::new();
        // Another file in the slot: left alone, and PengVIn's settings too.
        fs::write(&slot, b"the game's own").unwrap();
        assert_eq!(runtime_slot(&d).unwrap(), Loader::Unknown);
        assert!(install_pengvin(&d, &state(Loader::Unknown, false), Some(&config), &mut log).is_err());
        assert!(fs::read(&slot).unwrap() == b"the game's own" && !config.exists());
        install_pengvin(&d, &state(Loader::Original, false), Some(&config), &mut log).unwrap();
        assert_eq!(runtime_slot(&d).unwrap(), Loader::Truekeys { current: true });
        assert_eq!(fs::read(&kept).unwrap(), b"the game's own");
        assert!(fs::read_to_string(&config).unwrap().contains("keyboard_mouse = false"));
        // Again (an update): the kept file stays the game's.
        install_pengvin(&d, &state(Loader::Truekeys { current: false }, true), Some(&config), &mut log).unwrap();
        assert_eq!(fs::read(&kept).unwrap(), b"the game's own");
        uninstall_pengvin(&d, &state(Loader::Truekeys { current: true }, true), Some(&config), &mut log).unwrap();
        assert_eq!(fs::read(&slot).unwrap(), b"the game's own");
        assert!(!kept.exists());
        assert_eq!(fs::read_to_string(&config).unwrap(), "");
        // Never set up here: PengVIn's settings stay as they are.
        let set = pengvin::set("").unwrap();
        fs::write(&config, &set).unwrap();
        uninstall_pengvin(&d, &state(Loader::Original, false), Some(&config), &mut log).unwrap();
        assert_eq!(fs::read_to_string(&config).unwrap(), set);
        // The two stand-ins aren't mixed up.
        let dll = payload::pengvin().unwrap();
        assert!(dll.windows(RUNTIME_ORIGINAL.len()).any(|w| w == RUNTIME_ORIGINAL.as_bytes()));
        assert!(payload::standin().unwrap().windows(LOADER_ORIGINAL.len()).any(|w| w == LOADER_ORIGINAL.as_bytes()));
        fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(any(windows, unix))]
    #[test]
    fn backup_keeps_the_original_folder_name() {
        let d = folder("backup-name");
        #[cfg(windows)]
        let name = <std::ffi::OsString as std::os::windows::ffi::OsStringExt>::from_wide(&[0x61, 0xd800]);
        #[cfg(unix)]
        let name = <std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(vec![b'a', 0xff]);
        let dir = d.join(name);
        fs::create_dir(&dir).unwrap();
        let p = dir.join(INI);
        fs::write(&p, "old").unwrap();
        let backup = backup_ini(&p).unwrap();
        assert_eq!(backup, dir.join("truekeys.ini.before-1"));
        assert_eq!(fs::read(backup).unwrap(), b"old");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn backups_count_up() {
        let d = folder("backup");
        let p = d.join(INI);
        assert!(backup_ini(&p).is_err());
        let old = b"\xef\xbb\xbf[foot]\r\nZ = @LS_UP\r\n";
        fs::write(&p, old).unwrap();
        let first = d.join("truekeys.ini.before-1");
        // Force a read error after the destination was created.
        let unreadable = fs::OpenOptions::new().write(true).open(&p).unwrap();
        assert!(finish_backup(unreadable, fs::File::create_new(&first).unwrap(), &first).is_err());
        assert!(!first.exists());
        let other = d.join("other");
        fs::write(&other, "untouched").unwrap();
        fs::hard_link(&other, &first).unwrap();
        fs::create_dir(d.join("truekeys.ini.before-2")).unwrap();
        let mut backups = std::thread::scope(|s| {
            let a = s.spawn(|| backup_ini(&p).unwrap());
            let b = backup_ini(&p).unwrap();
            [a.join().unwrap(), b]
        });
        backups.sort();
        assert_eq!(backups, [d.join("truekeys.ini.before-3"), d.join("truekeys.ini.before-4")]);
        for path in backups {
            assert_eq!(fs::read(path).unwrap(), old);
        }
        assert_eq!(fs::read(p).unwrap(), old);
        assert_eq!(fs::read(other).unwrap(), b"untouched");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn asi_payload_matches_the_built_dll() {
        let dll = payload::asi().unwrap();
        assert_eq!(&dll[..2], b"MZ");
        assert!(dll.windows(MARK.len()).any(|w| w == MARK));
        let built = concat!(env!("CARGO_MANIFEST_DIR"), "/../target/asi/x86_64-pc-windows-msvc/release/truekeys_runtime.dll");
        assert_eq!(dll, fs::read(built).unwrap().as_slice());
    }

    #[test]
    fn native_asi_first_install_writes_asi_and_keeps_original_loader() {
        let d = folder("asi-first-install");
        let game_dir = d.join("game");
        let host_dir = d.join("lmb");
        let mods_dir = host_dir.join("mods");
        fs::create_dir_all(&game_dir).unwrap();
        fs::create_dir_all(&host_dir).unwrap();
        fs::write(game_dir.join(LOADER), b"stock fidelityfx loader").unwrap();

        // Missing parent directory fails fast.
        let bad_parent = d.join("missing-host").join("mods");
        assert!(inspect_with_options(&game_dir, &Options { asi_mods: Some(bad_parent.clone()), ..Default::default() }).is_err());
        assert!(install_with_options(&game_dir, &Options { asi_mods: Some(bad_parent), ..Default::default() }, &mut vec![]).is_err());

        // A file in place of mods_dir fails fast.
        let file_mods = host_dir.join("not-a-dir");
        fs::write(&file_mods, b"x").unwrap();
        assert!(inspect_with_options(&game_dir, &Options { asi_mods: Some(file_mods), ..Default::default() }).is_err());

        // Valid parent with not-yet-created mods_dir: inspect succeeds and install creates it.
        let options = Options { asi_mods: Some(mods_dir.clone()), ..Default::default() };
        let mut st = inspect_with_options(&game_dir, &options).unwrap();
        assert_eq!(st.asi, Some(Loader::Missing));
        assert!(!st.installed());
        st.game = Some(game_dir.join("game.exe"));
        st.loader = Loader::Original;

        let mut log = Vec::new();
        install_checked(&game_dir, &st, &options, &mut log).unwrap();

        assert!(mods_dir.is_dir());
        assert_eq!(fs::read(mods_dir.join(ASI)).unwrap(), payload::asi().unwrap());
        assert_eq!(fs::read(game_dir.join(LIBRARY)).unwrap(), payload::LIBRARY);
        assert_eq!(fs::read_to_string(game_dir.join(INI)).unwrap(), payload::INI);
        // Stock FidelityFX loader is untouched and no _original backup was created.
        assert_eq!(fs::read(game_dir.join(LOADER)).unwrap(), b"stock fidelityfx loader");
        assert!(!game_dir.join(LOADER_ORIGINAL).exists());

        let after = inspect_with_options(&game_dir, &options).unwrap();
        assert_eq!(after.asi, Some(Loader::Truekeys { current: true }));
        assert!(after.installed());
        assert!(after.up_to_date());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn native_asi_migrates_from_classic_standin_and_restores_original_loader() {
        let d = folder("asi-migrate-standin");
        let game_dir = d.join("game");
        let mods_dir = d.join("lmb").join("mods");
        fs::create_dir_all(&game_dir).unwrap();
        fs::create_dir_all(&mods_dir).unwrap();
        fs::write(game_dir.join(LOADER), payload::standin().unwrap()).unwrap();
        fs::write(game_dir.join(LOADER_ORIGINAL), b"stock fidelityfx loader").unwrap();

        let options = Options { asi_mods: Some(mods_dir.clone()), ..Default::default() };
        let mut st = inspect_with_options(&game_dir, &options).unwrap();
        assert!(st.standin_installed());
        assert_eq!(st.asi, Some(Loader::Missing));
        st.game = Some(game_dir.join("game.exe"));

        // Without verified original backup, migration refuses (Fail-Fast) without writing truekeys.asi.
        st.original_kept = false;
        assert!(install_checked(&game_dir, &st, &options, &mut vec![]).is_err());
        assert!(!mods_dir.join(ASI).exists());

        // With verified original backup, migration writes truekeys.asi, restores original loader and removes _original.dll.
        st.original_kept = true;
        let mut log = Vec::new();
        install_checked(&game_dir, &st, &options, &mut log).unwrap();

        assert_eq!(fs::read(mods_dir.join(ASI)).unwrap(), payload::asi().unwrap());
        assert_eq!(fs::read(game_dir.join(LOADER)).unwrap(), b"stock fidelityfx loader");
        assert!(!game_dir.join(LOADER_ORIGINAL).exists());
        assert_eq!(fs::read(game_dir.join(LIBRARY)).unwrap(), payload::LIBRARY);
        assert!(game_dir.join(INI).is_file());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn native_asi_update_replaces_stale_asi_and_keeps_custom_bindings() {
        let d = folder("asi-update");
        let game_dir = d.join("game");
        let mods_dir = d.join("vodka").join("mods");
        fs::create_dir_all(&game_dir).unwrap();
        fs::create_dir_all(&mods_dir).unwrap();
        fs::write(game_dir.join(LOADER), b"stock fidelityfx loader").unwrap();

        // Stale truekeys.asi containing the truekeys marker but older bytes.
        let mut stale_asi = payload::asi().unwrap().to_vec();
        stale_asi.push(0);
        fs::write(mods_dir.join(ASI), &stale_asi).unwrap();
        fs::write(game_dir.join(LIBRARY), b"old icons").unwrap();

        // Player-customized ini derived from an earlier default (or current default with custom edit).
        let base_ini = payload::PREVIOUS_INIS.first().map(|(_, text)| *text).unwrap_or(payload::INI);
        let custom_line = "K = JUMP";
        let custom_ini = format!("{base_ini}\n[foot]\n{custom_line}\n");
        fs::write(game_dir.join(INI), &custom_ini).unwrap();

        let options = Options { asi_mods: Some(mods_dir.clone()), ..Default::default() };
        let mut st = inspect_with_options(&game_dir, &options).unwrap();
        assert_eq!(st.asi, Some(Loader::Truekeys { current: false }));
        assert!(st.installed());
        assert!(!st.up_to_date());
        st.game = Some(game_dir.join("game.exe"));
        st.loader = Loader::Original;

        let mut log = Vec::new();
        install_checked(&game_dir, &st, &options, &mut log).unwrap();

        assert_eq!(fs::read(mods_dir.join(ASI)).unwrap(), payload::asi().unwrap());
        assert_eq!(fs::read(game_dir.join(LIBRARY)).unwrap(), payload::LIBRARY);
        assert_eq!(fs::read(game_dir.join(LOADER)).unwrap(), b"stock fidelityfx loader");
        let updated_ini = fs::read_to_string(game_dir.join(INI)).unwrap();
        assert!(updated_ini.contains(custom_line), "custom binding lost:\n{updated_ini}");

        let after = inspect_with_options(&game_dir, &options).unwrap();
        assert_eq!(after.asi, Some(Loader::Truekeys { current: true }));
        assert!(after.up_to_date());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn native_asi_uninstall_cleans_asi_and_game_artifacts() {
        let d = folder("asi-uninstall");
        let game_dir = d.join("game");
        let mods_dir = d.join("suspect").join("mods");
        fs::create_dir_all(&game_dir).unwrap();
        fs::create_dir_all(&mods_dir).unwrap();
        fs::write(game_dir.join(LOADER), b"stock fidelityfx loader").unwrap();
        fs::write(mods_dir.join("other_mod.asi"), b"other").unwrap();
        fs::write(mods_dir.join(ASI), payload::asi().unwrap()).unwrap();
        fs::write(game_dir.join(LIBRARY), payload::LIBRARY).unwrap();
        fs::write(game_dir.join(INI), payload::INI).unwrap();
        fs::write(game_dir.join("truekeys.log"), b"log").unwrap();

        let options = Options { asi_mods: Some(mods_dir.clone()), ..Default::default() };
        let st = inspect_with_options(&game_dir, &options).unwrap();
        assert!(st.anything());
        assert!(st.installed());

        let mut log = Vec::new();
        uninstall_with_options(&game_dir, &options, &mut log).unwrap();

        assert!(!mods_dir.join(ASI).exists());
        assert_eq!(fs::read(mods_dir.join("other_mod.asi")).unwrap(), b"other");
        assert!(!game_dir.join(LIBRARY).exists());
        assert!(!game_dir.join(INI).exists());
        assert!(!game_dir.join("truekeys.log").exists());
        assert_eq!(fs::read(game_dir.join(LOADER)).unwrap(), b"stock fidelityfx loader");
        assert!(!inspect_with_options(&game_dir, &options).unwrap().anything());

        // Unrecognized truekeys.asi is neither overwritten on install nor deleted on uninstall.
        fs::write(mods_dir.join(ASI), b"foreign asi").unwrap();
        let mut foreign = inspect_with_options(&game_dir, &options).unwrap();
        assert_eq!(foreign.asi, Some(Loader::Unknown));
        foreign.game = Some(game_dir.join("game.exe"));
        assert!(install_checked(&game_dir, &foreign, &options, &mut vec![]).is_err());
        uninstall_with_options(&game_dir, &options, &mut vec![]).unwrap();
        assert_eq!(fs::read(mods_dir.join(ASI)).unwrap(), b"foreign asi");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn resolve_and_validate_asi_mods_expands_env_and_rejects_bad_paths() {
        let d = folder("asi-path-validation");
        let game_dir = d.join("game");
        let host_dir = d.join("Suspect");
        let mods_dir = host_dir.join("mods");
        fs::create_dir_all(&game_dir).unwrap();
        fs::create_dir_all(&mods_dir).unwrap();

        // Pure whitespace path is rejected.
        assert!(inspect_asi_slot(Path::new("   ")).is_err());
        assert!(uninstall_with_options(&game_dir, &Options { asi_mods: Some(PathBuf::from("  \t ")), ..Default::default() }, &mut vec![]).is_err());

        // Path ending in .asi (whether or not the file exists) is rejected cleanly.
        let asi_file_path = mods_dir.join(ASI);
        let err = inspect_asi_slot(&asi_file_path).unwrap_err().to_string();
        assert!(err.contains(".asi"), "{err}");
        assert!(uninstall_with_options(&game_dir, &Options { asi_mods: Some(asi_file_path.clone()), ..Default::default() }, &mut vec![]).is_err());
        fs::write(&asi_file_path, payload::asi().unwrap()).unwrap();
        assert!(inspect_asi_slot(&asi_file_path).is_err());
        fs::remove_file(&asi_file_path).unwrap();

        // A directory named `truekeys.asi` inside mods_dir is reported as Loader::Unknown, not Missing.
        fs::create_dir(&asi_file_path).unwrap();
        assert_eq!(inspect_asi_slot(&mods_dir).unwrap(), Loader::Unknown);
        let mut st_dir = inspect_with_options(&game_dir, &Options { asi_mods: Some(mods_dir.clone()), ..Default::default() }).unwrap();
        assert_eq!(st_dir.asi, Some(Loader::Unknown));
        st_dir.game = Some(game_dir.join("game.exe"));
        assert!(install_checked(&game_dir, &st_dir, &Options { asi_mods: Some(mods_dir.clone()), ..Default::default() }, &mut vec![]).is_err());
        fs::remove_dir(&asi_file_path).unwrap();

        // %VAR% expansion works (using a real existing env var like TEMP/TMP or PATH root, plus unknown vars preserved).
        let (var_name, var_val) = ["TEMP", "TMP", "LOCALAPPDATA", "HOME"]
            .into_iter()
            .find_map(|k| std::env::var_os(k).map(|v| (k, PathBuf::from(v))))
            .expect("at least one standard env var present");
        let expanded = resolve_asi_mods(Path::new(&format!("  %{var_name}%\\Suspect\\mods  ")));
        assert_eq!(expanded, var_val.join("Suspect").join("mods"));
        // Undefined %VAR% is left intact without eating subsequent valid %VAR%.
        let mixed = resolve_asi_mods(Path::new(&format!("prefix%NO_SUCH_TRUEKEYS_VAR_12345%mid%{var_name}%")));
        assert_eq!(
            mixed,
            PathBuf::from(format!("prefix%NO_SUCH_TRUEKEYS_VAR_12345%mid{}", var_val.display()))
        );
        // End-to-end inspect + install + uninstall through %VAR% path inside temp dir.
        if let Some(rel) = mods_dir.strip_prefix(&var_val).ok() {
            let env_mods = PathBuf::from(format!("  %{var_name}%\\{}  ", rel.display()));
            let opts = Options { asi_mods: Some(env_mods), ..Default::default() };
            let mut st = inspect_with_options(&game_dir, &opts).unwrap();
            assert_eq!(st.asi, Some(Loader::Missing));
            st.game = Some(game_dir.join("game.exe"));
            st.loader = Loader::Original;
            install_checked(&game_dir, &st, &opts, &mut vec![]).unwrap();
            assert_eq!(fs::read(mods_dir.join(ASI)).unwrap(), payload::asi().unwrap());
            uninstall_with_options(&game_dir, &opts, &mut vec![]).unwrap();
            assert!(!mods_dir.join(ASI).exists());
        }

        fs::remove_dir_all(&d).unwrap();
    }
}
