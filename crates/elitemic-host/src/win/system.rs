//! Process token, elevation and the audio services.

use std::io;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, LUID};
use windows::Win32::Security::*;
use windows::Win32::System::Services::*;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

fn token(access: TOKEN_ACCESS_MASK) -> io::Result<HANDLE> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut token) }?;
    Ok(token)
}

pub fn is_elevated() -> bool {
    let Ok(token) = token(TOKEN_QUERY) else { return false };
    let mut elevation = TOKEN_ELEVATION::default();
    let mut size = 0;
    let ok = unsafe {
        GetTokenInformation(token, TokenElevation, Some(&mut elevation as *mut _ as *mut _), size_of::<TOKEN_ELEVATION>() as u32, &mut size)
    }
    .is_ok();
    unsafe {
        let _ = CloseHandle(token);
    }
    ok && elevation.TokenIsElevated != 0
}

/// Lets `reg::Key::create(.., true)` write the endpoint keys owned by the audio services.
pub fn enable_backup_privileges() -> Result<()> {
    let token = token(TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY).context("OpenProcessToken")?;
    let result = (|| -> Result<()> {
        for name in [SE_BACKUP_NAME, SE_RESTORE_NAME] {
            let mut luid = LUID::default();
            unsafe { LookupPrivilegeValueW(PCWSTR::null(), name, &mut luid) }?;
            let privileges = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }],
            };
            unsafe { AdjustTokenPrivileges(token, false, Some(&privileges), 0, None, None) }?;
            // AdjustTokenPrivileges succeeds with ERROR_NOT_ALL_ASSIGNED when the privilege is missing.
            let last = io::Error::last_os_error();
            if last.raw_os_error() == Some(1300) {
                bail!("the account lacks {}", unsafe { name.to_string() }.unwrap_or_default());
            }
        }
        Ok(())
    })();
    unsafe {
        let _ = CloseHandle(token);
    }
    result
}

struct Service(SC_HANDLE);

impl Drop for Service {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}

fn state(service: &Service) -> Result<SERVICE_STATUS_CURRENT_STATE> {
    let mut status = SERVICE_STATUS::default();
    unsafe { QueryServiceStatus(service.0, &mut status) }?;
    Ok(status.dwCurrentState)
}

fn wait_for(service: &Service, wanted: SERVICE_STATUS_CURRENT_STATE, name: &str) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(30);
    while state(service)? != wanted {
        if Instant::now() > deadline {
            bail!("service {name} did not reach state {}", wanted.0);
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}

/// Restarts the Windows audio stack so it re-reads the endpoint effect registration: the
/// endpoint builder (where FxProperties is read) and every service that was running on top
/// of it (Audiosrv, vendor audio services), which are started again afterwards.
pub fn restart_audio() -> Result<()> {
    const ROOT: &str = "AudioEndpointBuilder";
    let manager = Service(unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE) }.context("OpenSCManager")?);
    let open = |name: &str| -> Result<Service> {
        let access = SERVICE_QUERY_STATUS | SERVICE_START | SERVICE_STOP | SERVICE_ENUMERATE_DEPENDENTS;
        Ok(Service(unsafe { OpenServiceW(manager.0, &HSTRING::from(name), access) }.with_context(|| format!("OpenService {name}"))?))
    };
    let root = open(ROOT)?;
    // Active dependents, ordered so that stopping them front to back is safe.
    let mut needed = 0u32;
    let mut count = 0u32;
    let _ = unsafe { EnumDependentServicesW(root.0, SERVICE_ACTIVE, None, 0, &mut needed, &mut count) };
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8) + 1];
    let mut dependents = Vec::new();
    if needed > 0 {
        unsafe { EnumDependentServicesW(root.0, SERVICE_ACTIVE, Some(buffer.as_mut_ptr() as *mut ENUM_SERVICE_STATUSW), (buffer.len() * 8) as u32, &mut needed, &mut count) }
            .context("EnumDependentServices")?;
        let entries = unsafe { std::slice::from_raw_parts(buffer.as_ptr() as *const ENUM_SERVICE_STATUSW, count as usize) };
        dependents = entries.iter().filter_map(|e| unsafe { e.lpServiceName.to_string() }.ok()).collect();
    }
    if !dependents.iter().any(|d| d.eq_ignore_ascii_case("Audiosrv")) {
        dependents.push("Audiosrv".into());
    }
    // Whatever fails while stopping, everything that ran is started again; the first error
    // is reported (the change then applies after a reboot).
    let mut first_error: Option<anyhow::Error> = None;
    for name in dependents.iter().chain([&ROOT.to_string()]) {
        let stopped = open(name).and_then(|service| {
            if state(&service)? != SERVICE_STOPPED {
                let mut status = SERVICE_STATUS::default();
                unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) }.with_context(|| format!("stop {name}"))?;
                wait_for(&service, SERVICE_STOPPED, name)?;
            }
            Ok(())
        });
        if let Err(error) = stopped {
            first_error.get_or_insert(error);
            break;
        }
    }
    for name in [&ROOT.to_string()].into_iter().chain(dependents.iter().rev()) {
        let started = open(name).and_then(|service| {
            if state(&service)? != SERVICE_RUNNING {
                if let Err(error) = unsafe { StartServiceW(service.0, None) } {
                    // Already started as a dependency of something else.
                    if error.code().0 as u32 != 0x8007_0420 {
                        return Err(anyhow::Error::from(error).context(format!("start {name}")));
                    }
                }
                wait_for(&service, SERVICE_RUNNING, name)?;
            }
            Ok(())
        });
        if let Err(error) = started {
            first_error.get_or_insert(error);
        }
    }
    if let Some(error) = first_error {
        return Err(error.context("could not restart the audio services; reboot to apply the change"));
    }
    Ok(())
}

/// ShellExecuteEx "runas": the UAC prompt. Returns the child's exit code.
pub fn shell_runas(exe: &std::path::Path, args: &[String]) -> Result<u32> {
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SEE_MASK_NO_CONSOLE, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    let quoted: Vec<String> = args.iter().map(|a| if a.contains([' ', '"']) || a.is_empty() { format!("\"{}\"", a.replace('"', "\\\"")) } else { a.clone() }).collect();
    let (file, params, verb) = (HSTRING::from(exe.as_os_str()), HSTRING::from(quoted.join(" ")), HSTRING::from("runas"));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NO_CONSOLE,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.map_err(|e| {
        if e.code().0 as u32 == 0x8007_04C7 {
            anyhow::anyhow!("administrator rights were not granted")
        } else {
            anyhow::Error::from(e).context("ShellExecuteEx")
        }
    })?;
    let mut code = 1u32;
    unsafe {
        WaitForSingleObject(info.hProcess, INFINITE);
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
    }
    Ok(code)
}

/// `%SystemRoot%\System32\x.dll`, as the registry stores effect DLLs, with the variables filled in.
pub fn expand(path: &str) -> String {
    let mut out = String::new();
    let mut rest = path.trim().trim_matches('"');
    while let Some((before, after)) = rest.split_once('%') {
        out.push_str(before);
        match after.split_once('%') {
            Some((name, tail)) => {
                match std::env::var(name) {
                    Ok(value) => out.push_str(&value),
                    Err(_) => out.push_str(&format!("%{name}%")),
                }
                rest = tail;
            }
            None => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// CompanyName from a file's version resource ("Microsoft Corporation" for Windows' own effects).
pub fn file_company(path: &str) -> Option<String> {
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    let file = HSTRING::from(expand(path));
    let size = unsafe { GetFileVersionInfoSizeW(&file, None) };
    if size == 0 {
        return None;
    }
    let mut data = vec![0u8; size as usize];
    unsafe { GetFileVersionInfoW(&file, None, size, data.as_mut_ptr() as *mut _) }.ok()?;
    let query = |name: &str| -> Option<&[u16]> {
        let (mut value, mut len) = (std::ptr::null_mut(), 0u32);
        let found = unsafe { VerQueryValueW(data.as_ptr() as *const _, &HSTRING::from(name), &mut value, &mut len) }.as_bool();
        (found && !value.is_null() && len > 0).then(|| unsafe { std::slice::from_raw_parts(value as *const u16, len as usize) })
    };
    // Pairs of (language, code page).
    let translations = query(r"\VarFileInfo\Translation")?;
    let (language, code_page) = (*translations.first()?, *translations.get(1)?);
    let company = query(&format!(r"\StringFileInfo\{language:04x}{code_page:04x}\CompanyName"))?;
    Some(String::from_utf16_lossy(company).trim_end_matches('\0').trim().to_string())
}
