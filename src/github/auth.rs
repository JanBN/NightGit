//! GitHub authentication:
//! 1. Saved Personal Access Token in Windows Credential Manager (`CredReadW` / `CredWriteW`).
//! 2. GitHub CLI (`gh auth token --hostname <host>`).
//! 3. Git Credential Manager (`git credential fill` with `GIT_TERMINAL_PROMPT=0`).
use super::GitHubRepo;
use std::ffi::OsStr;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::ptr;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthSource {
    SavedToken,
    GitHubCli,
    GitCredentialManager,
    None,
}

impl AuthSource {
    pub fn label(&self) -> &'static str {
        match self {
            Self::SavedToken => "Saved Token (Windows Credential Manager)",
            Self::GitHubCli => "GitHub CLI (gh)",
            Self::GitCredentialManager => "Git Credential Manager",
            Self::None => "Not authenticated (public read-only)",
        }
    }
}

#[derive(Clone, Debug)]
pub enum GitHubAuth {
    Token { token: String, source: AuthSource },
    None,
}

impl GitHubAuth {
    pub fn is_authenticated(&self) -> bool {
        !matches!(self, Self::None)
    }

    pub fn source(&self) -> AuthSource {
        match self {
            Self::Token { source, .. } => source.clone(),
            Self::None => AuthSource::None,
        }
    }

    pub fn header_value(&self) -> Option<String> {
        match self {
            Self::Token { token, .. } => Some(format!("Bearer {token}")),
            Self::None => None,
        }
    }
}

/// Resolve credentials for `repo` without prompting interactively.
pub fn resolve(repo: &GitHubRepo) -> GitHubAuth {
    resolve_for_host(&repo.host)
}

/// Resolve credentials for a GitHub host (e.g. `github.com` or custom GHES host).
pub fn resolve_for_host(host: &str) -> GitHubAuth {
    if let Some(token) = read_token(host) {
        return GitHubAuth::Token { token, source: AuthSource::SavedToken };
    }
    if let Some(token) = gh_cli_token(host) {
        return GitHubAuth::Token { token, source: AuthSource::GitHubCli };
    }
    if let Some(token) = git_credential_fill(host) {
        return GitHubAuth::Token { token, source: AuthSource::GitCredentialManager };
    }
    GitHubAuth::None
}

pub fn cred_target(host: &str) -> String {
    format!("NightGit:github:{}", host.trim().to_ascii_lowercase())
}

pub fn has_saved_token(host: &str) -> bool {
    read_token(host).is_some()
}

// ---------------------------------------------------------------------------
// Windows Credential Manager (advapi32.dll)
// ---------------------------------------------------------------------------

const CRED_TYPE_GENERIC: u32 = 1;
const CRED_PERSIST_LOCAL_MACHINE: u32 = 2;

#[repr(C)]
struct CredentialW {
    flags: u32,
    cred_type: u32,
    target_name: *mut u16,
    comment: *mut u16,
    last_written: u64,
    credential_blob_size: u32,
    credential_blob: *mut u8,
    persist: u32,
    attribute_count: u32,
    attributes: *mut core::ffi::c_void,
    target_alias: *mut u16,
    user_name: *mut u16,
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn CredReadW(
        target_name: *const u16,
        cred_type: u32,
        flags: u32,
        credential: *mut *mut CredentialW,
    ) -> i32;
    fn CredWriteW(credential: *mut CredentialW, flags: u32) -> i32;
    fn CredDeleteW(target_name: *const u16, cred_type: u32, flags: u32) -> i32;
    fn CredFree(buffer: *mut core::ffi::c_void);
}

fn wide_z(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

pub fn save_token(host: &str, token: &str) -> Result<(), String> {
    let token = token.trim();
    if token.is_empty() {
        return Err("Token cannot be empty.".into());
    }
    let target = cred_target(host);
    let mut target_w = wide_z(&target);
    let mut user_w = wide_z("token");
    let mut blob = token.as_bytes().to_vec();
    let mut cred = CredentialW {
        flags: 0,
        cred_type: CRED_TYPE_GENERIC,
        target_name: target_w.as_mut_ptr(),
        comment: ptr::null_mut(),
        last_written: 0,
        credential_blob_size: blob.len() as u32,
        credential_blob: blob.as_mut_ptr(),
        persist: CRED_PERSIST_LOCAL_MACHINE,
        attribute_count: 0,
        attributes: ptr::null_mut(),
        target_alias: ptr::null_mut(),
        user_name: user_w.as_mut_ptr(),
    };
    let ok = unsafe { CredWriteW(&mut cred, 0) };
    if ok != 0 {
        Ok(())
    } else {
        Err(format!("Failed to save token: {}", std::io::Error::last_os_error()))
    }
}

/// Target used before the app was renamed from RustGit.
fn old_cred_target(host: &str) -> String {
    cred_target(host).replacen("NightGit:", "RustGit:", 1)
}

pub fn read_token(host: &str) -> Option<String> {
    read_target(&cred_target(host)).or_else(|| read_target(&old_cred_target(host)))
}

fn read_target(target: &str) -> Option<String> {
    let target_w = wide_z(target);
    let mut cred_ptr: *mut CredentialW = ptr::null_mut();
    let ok = unsafe { CredReadW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred_ptr) };
    if ok == 0 || cred_ptr.is_null() {
        return None;
    }
    let result = unsafe {
        let cred = &*cred_ptr;
        if cred.credential_blob.is_null() || cred.credential_blob_size == 0 {
            None
        } else {
            let slice = std::slice::from_raw_parts(
                cred.credential_blob,
                cred.credential_blob_size as usize,
            );
            String::from_utf8(slice.to_vec()).ok().map(|s| s.trim().to_string())
        }
    };
    unsafe { CredFree(cred_ptr.cast()) };
    result.filter(|s| !s.is_empty())
}

pub fn delete_token(host: &str) -> Result<(), String> {
    // Both, or the old entry would come back through the fallback in `read_token`.
    delete_target(&old_cred_target(host))?;
    delete_target(&cred_target(host))
}

fn delete_target(target: &str) -> Result<(), String> {
    let target_w = wide_z(target);
    let ok = unsafe { CredDeleteW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0) };
    if ok != 0 {
        Ok(())
    } else {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(1168) {
            Ok(())
        } else {
            Err(format!("Failed to delete token: {err}"))
        }
    }
}

// ---------------------------------------------------------------------------
// GitHub CLI (`gh auth token`)
// ---------------------------------------------------------------------------

fn gh_cli_token(host: &str) -> Option<String> {
    static CACHE: OnceLock<Mutex<Option<(String, Instant, Option<String>)>>> = OnceLock::new();
    let lock = CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = lock.lock()
        && let Some((cached_host, ts, cached)) = guard.as_ref()
        && cached_host.eq_ignore_ascii_case(host)
        && ts.elapsed() < Duration::from_secs(60)
    {
        return cached.clone();
    }

    let out = Command::new("gh")
        .args(["auth", "token", "--hostname", host])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok();

    let token = out.and_then(|o| {
        if o.status.success() {
            let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
            (!s.is_empty()).then_some(s)
        } else {
            None
        }
    });

    if let Ok(mut guard) = lock.lock() {
        *guard = Some((host.to_string(), Instant::now(), token.clone()));
    }
    token
}

// ---------------------------------------------------------------------------
// Git Credential Manager (`git credential fill`)
// ---------------------------------------------------------------------------

fn git_credential_fill(host: &str) -> Option<String> {
    let mut child = Command::new("git")
        .args(["credential", "fill"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    if let Some(mut stdin) = child.stdin.take() {
        let _ = writeln!(stdin, "protocol=https");
        let _ = writeln!(stdin, "host={host}");
        let _ = writeln!(stdin);
    }

    let out = child.wait_with_output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some(pass) = line.strip_prefix("password=") {
            let trimmed = pass.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}
