//! Volání Windows: seznam jednotek, atributy souborů a formátovací okno.
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::Globalization::{GetUserDefaultUILanguage, MultiByteToWideChar, CP_ACP};
use windows_sys::Win32::UI::Shell::{SHFormatDrive, ShellExecuteW};

const DRIVE_REMOVABLE: u32 = 2;

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}

fn from_wide(b: &[u16]) -> String {
    String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())])
}

/// Text v kódové stránce Windows, tak ho píše tar.
pub fn from_ansi(b: &[u8]) -> String {
    if b.is_empty() { return String::new() }
    let mut out = vec![0u16; b.len()];
    let n = unsafe { MultiByteToWideChar(CP_ACP, 0, b.as_ptr(), b.len() as i32, out.as_mut_ptr(), out.len() as i32) };
    String::from_utf16_lossy(&out[..n.max(0) as usize])
}

#[derive(Clone, Debug, PartialEq)]
pub struct Drive {
    pub letter: char,
    pub label: String,
    /// Prázdné, když karta není naformátovaná nebo ve čtečce chybí.
    pub fs: String,
    pub total: u64,
    pub free: u64,
}

impl Drive {
    pub fn root(&self) -> PathBuf {
        PathBuf::from(format!("{}:\\", self.letter))
    }
}

/// Jen vyměnitelné jednotky, aby nešlo omylem vybrat systémový disk.
pub fn removable_drives() -> Vec<Drive> {
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8).filter(|i| mask >> i & 1 == 1).map(|i| (b'A' + i) as char).filter_map(|letter| {
        let root = wide(format!("{letter}:\\").as_ref());
        if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_REMOVABLE {
            return None;
        }
        let (label, fs) = volume(&root);
        let (total, free) = space(&root);
        Some(Drive { letter, label, fs, total, free })
    }).collect()
}

fn volume(root: &[u16]) -> (String, String) {
    let (mut label, mut fs) = ([0u16; 261], [0u16; 261]);
    let null = std::ptr::null_mut();
    let ok = unsafe { GetVolumeInformationW(root.as_ptr(), label.as_mut_ptr(), 261, null, null, null, fs.as_mut_ptr(), 261) };
    if ok == 0 { (String::new(), String::new()) } else { (from_wide(&label), from_wide(&fs)) }
}

fn space(root: &[u16]) -> (u64, u64) {
    let (mut free, mut total) = (0u64, 0u64);
    unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) };
    (total, free)
}

pub fn free_space(p: &Path) -> (u64, u64) {
    space(&wide(p.as_os_str()))
}

pub fn file_system(p: &Path) -> String {
    let mut r = [0u16; 300];
    let ok = unsafe { GetVolumePathNameW(wide(p.as_os_str()).as_ptr(), r.as_mut_ptr(), 300) };
    if ok == 0 { String::new() } else { volume(&r).1 }
}

pub fn attributes(p: &Path) -> Option<u32> {
    let a = unsafe { GetFileAttributesW(wide(p.as_os_str()).as_ptr()) };
    (a != INVALID_FILE_ATTRIBUTES).then_some(a)
}

pub fn is_system(p: &Path) -> bool {
    attributes(p).is_some_and(|a| a & FILE_ATTRIBUTE_SYSTEM != 0)
}

pub fn add_attributes(p: &Path, add: u32) -> std::io::Result<()> {
    let a = attributes(p).ok_or_else(std::io::Error::last_os_error)?;
    if a & add == add {
        return Ok(());
    }
    if unsafe { SetFileAttributesW(wide(p.as_os_str()).as_ptr(), a | add) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

pub fn clear_readonly(p: &Path) {
    if let Some(a) = attributes(p) {
        let hidden_ro = FILE_ATTRIBUTE_READONLY;
        if a & hidden_ro != 0 {
            unsafe { SetFileAttributesW(wide(p.as_os_str()).as_ptr(), a & !hidden_ro) };
        }
    }
}

pub const SYSTEM: u32 = FILE_ATTRIBUTE_SYSTEM;
pub const HIDDEN: u32 = FILE_ATTRIBUTE_HIDDEN;

/// Otevře standardní okno Windows pro formátování. O smazání rozhoduje uživatel až v něm.
pub fn format_dialog(letter: char) {
    std::thread::spawn(move || unsafe {
        SHFormatDrive(std::ptr::null_mut(), (letter as u8 - b'A') as u32, 0xFFFF, 0);
    });
}

/// Místní čas jako 2026-12-26_14-05-09, vhodný do názvu složky.
pub fn timestamp() -> String {
    let mut t = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut t) };
    format!("{:04}-{:02}-{:02}_{:02}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

/// Čeština nebo slovenština ve Windows znamená české rozhraní, jinak anglické.
pub fn prefers_czech() -> bool {
    matches!(unsafe { GetUserDefaultUILanguage() } & 0x3ff, 0x05 | 0x1b)
}

/// Otevře složku v Průzkumníku nebo https adresu v prohlížeči. Nic jiného nespouští.
pub fn open(what: &str) {
    if !what.starts_with("https://") && !Path::new(what).is_dir() {
        return;
    }
    let verb = wide("open".as_ref());
    unsafe { ShellExecuteW(std::ptr::null_mut(), verb.as_ptr(), wide(what.as_ref()).as_ptr(), std::ptr::null(), std::ptr::null(), 1) };
}

pub fn is_removable(p: &Path) -> bool {
    unsafe { GetDriveTypeW(wide(p.as_os_str()).as_ptr()) == DRIVE_REMOVABLE }
}

/// O kolik řádků má seznam poskočit na jeden zub kolečka, podle nastavení myši ve Windows.
pub fn wheel_lines() -> u32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETWHEELSCROLLLINES};
    let mut n: u32 = 3;
    let ok = unsafe { SystemParametersInfoW(SPI_GETWHEELSCROLLLINES, 0, &mut n as *mut u32 as *mut _, 0) };
    // Nejvyšší hodnota znamená „po stránkách“.
    if ok == 0 { 3 } else { n.clamp(1, 12) }
}

/// Program tar z Windows, bez okna konzole. Kromě tar umí číst i rar a 7z.
pub fn tar() -> std::io::Result<std::process::Command> {
    let root = std::env::var_os("SystemRoot").ok_or(std::io::ErrorKind::NotFound)?;
    let mut c = std::process::Command::new(PathBuf::from(root).join("System32").join("tar.exe"));
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000);
    Ok(c)
}
