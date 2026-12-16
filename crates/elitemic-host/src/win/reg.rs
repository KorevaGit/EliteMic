//! Minimal HKLM registry access. Endpoint keys under MMDevices belong to the audio services;
//! with `backup` set the key is opened through the backup/restore privileges (administrators
//! hold them), which writes there without taking ownership or changing ACLs.

use std::io;

use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::*;

fn check(code: WIN32_ERROR, what: &str) -> io::Result<()> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        let error = io::Error::from_raw_os_error(code.0 as i32);
        Err(io::Error::new(error.kind(), format!("{what}: {error}")))
    }
}

fn missing(code: WIN32_ERROR) -> bool {
    code == ERROR_FILE_NOT_FOUND
}

pub struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Value {
    pub kind: u32,
    pub data: Vec<u8>,
}

impl Value {
    pub fn string(s: &str) -> Self {
        Self { kind: REG_SZ.0, data: wide_bytes(s) }
    }

    pub fn dword(v: u32) -> Self {
        Self { kind: REG_DWORD.0, data: v.to_le_bytes().to_vec() }
    }

    pub fn as_string(&self) -> Option<String> {
        if self.kind != REG_SZ.0 && self.kind != REG_EXPAND_SZ.0 && self.kind != REG_MULTI_SZ.0 {
            return None;
        }
        let wide: Vec<u16> = self.data.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        Some(String::from_utf16_lossy(wide.split(|c| *c == 0).next().unwrap_or(&[])))
    }

    pub fn as_dword(&self) -> Option<u32> {
        if self.kind != REG_DWORD.0 {
            return None;
        }
        self.data.first_chunk::<4>().map(|b| u32::from_le_bytes(*b))
    }

    /// For the diagnostic report: strings as text, numbers as numbers, the rest as hex.
    pub fn describe(&self) -> String {
        if self.kind == REG_MULTI_SZ.0 {
            let wide: Vec<u16> = self.data.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
            let parts: Vec<String> = wide.split(|c| *c == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect();
            return format!("[{}]", parts.join(", "));
        }
        if let Some(text) = self.as_string() {
            return text;
        }
        if let Some(number) = self.as_dword() {
            return format!("dword {number}");
        }
        let hex: String = self.data.iter().take(48).map(|b| format!("{b:02x}")).collect();
        format!("type {} {hex}{}", self.kind, if self.data.len() > 48 { "…" } else { "" })
    }
}

/// UTF-16LE with a terminating NUL, as REG_SZ wants it.
fn wide_bytes(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

pub enum Access {
    Read,
    Write,
}

impl Key {
    /// Opens an existing HKLM key; `Ok(None)` if it does not exist.
    pub fn open(path: &str, access: Access) -> io::Result<Option<Key>> {
        let mut key = HKEY::default();
        let name = HSTRING::from(path);
        let code = unsafe {
            match access {
                Access::Read => RegOpenKeyExW(HKEY_LOCAL_MACHINE, &name, None, KEY_READ | KEY_WOW64_64KEY, &mut key),
                Access::Write => RegOpenKeyExW(HKEY_LOCAL_MACHINE, &name, None, KEY_READ | KEY_WRITE | KEY_WOW64_64KEY, &mut key),
            }
        };
        if missing(code) {
            return Ok(None);
        }
        check(code, path)?;
        Ok(Some(Key(key)))
    }

    /// Opens or creates an HKLM key. `backup`: through SeBackupPrivilege/SeRestorePrivilege,
    /// see the module docs; the caller enables them first (`system::enable_backup_privileges`).
    pub fn create(path: &str, backup: bool) -> io::Result<Key> {
        let mut key = HKEY::default();
        let options = if backup { REG_OPTION_BACKUP_RESTORE } else { REG_OPTION_NON_VOLATILE };
        let code = unsafe {
            RegCreateKeyExW(HKEY_LOCAL_MACHINE, &HSTRING::from(path), None, PCWSTR::null(), options, KEY_READ | KEY_WRITE | KEY_WOW64_64KEY, None, &mut key, None)
        };
        check(code, path)?;
        Ok(Key(key))
    }

    pub fn get(&self, name: &str) -> io::Result<Option<Value>> {
        let name_w = HSTRING::from(name);
        let mut kind = REG_VALUE_TYPE::default();
        let mut size = 0u32;
        let code = unsafe { RegQueryValueExW(self.0, &name_w, None, Some(&mut kind), None, Some(&mut size)) };
        if missing(code) {
            return Ok(None);
        }
        check(code, name)?;
        let mut data = vec![0u8; size as usize];
        let code = unsafe { RegQueryValueExW(self.0, &name_w, None, Some(&mut kind), Some(data.as_mut_ptr()), Some(&mut size)) };
        check(code, name)?;
        data.truncate(size as usize);
        Ok(Some(Value { kind: kind.0, data }))
    }

    pub fn get_string(&self, name: &str) -> Option<String> {
        self.get(name).ok().flatten().and_then(|v| v.as_string())
    }

    pub fn set(&self, name: &str, value: &Value) -> io::Result<()> {
        let code = unsafe { RegSetValueExW(self.0, &HSTRING::from(name), None, REG_VALUE_TYPE(value.kind), Some(&value.data)) };
        check(code, name)
    }

    pub fn delete(&self, name: &str) -> io::Result<()> {
        let code = unsafe { RegDeleteValueW(self.0, &HSTRING::from(name)) };
        if missing(code) {
            return Ok(());
        }
        check(code, name)
    }

    /// Every value of the key, in registry order.
    pub fn values(&self) -> Vec<(String, Value)> {
        let mut names = Vec::new();
        let mut buf = [0u16; 512];
        for index in 0.. {
            let mut len = buf.len() as u32;
            let code = unsafe { RegEnumValueW(self.0, index, Some(PWSTR(buf.as_mut_ptr())), &mut len, None, None, None, None) };
            if code != ERROR_SUCCESS && code != ERROR_MORE_DATA {
                break;
            }
            if code == ERROR_SUCCESS {
                names.push(String::from_utf16_lossy(&buf[..len as usize]));
            }
        }
        names.into_iter().filter_map(|name| self.get(&name).ok().flatten().map(|value| (name, value))).collect()
    }

    pub fn subkeys(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut buf = [0u16; 256];
        for index in 0.. {
            let mut len = buf.len() as u32;
            let code = unsafe { RegEnumKeyExW(self.0, index, Some(PWSTR(buf.as_mut_ptr())), &mut len, None, None, None, None) };
            if code == ERROR_NO_MORE_ITEMS || (code != ERROR_SUCCESS && code != ERROR_MORE_DATA) {
                break;
            }
            if code == ERROR_SUCCESS {
                out.push(String::from_utf16_lossy(&buf[..len as usize]));
            }
        }
        out
    }
}

/// Deletes an HKLM key with everything below it; missing keys are fine.
pub fn delete_tree(path: &str) -> io::Result<()> {
    let code = unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, &HSTRING::from(path)) };
    if missing(code) {
        return Ok(());
    }
    check(code, path)?;
    let (parent, leaf) = path.rsplit_once('\\').unwrap_or(("", path));
    if let Some(parent) = Key::open(parent, Access::Write)? {
        let code = unsafe { RegDeleteKeyExW(parent.0, &HSTRING::from(leaf), KEY_WOW64_64KEY.0, None) };
        if !missing(code) {
            check(code, path)?;
        }
    }
    Ok(())
}
