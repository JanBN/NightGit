//! Azure DevOps authentication:
//! 1. Saved PAT in Windows Credential Manager (`CredReadW` / `CredWriteW`) or in the
//!    macOS Keychain.
//! 2. Git Credential Manager (`git credential fill` with `GIT_TERMINAL_PROMPT=0`).
//! 3. Azure CLI (`az account get-access-token` for the Azure DevOps resource ID).
use super::AzureRepo;
use crate::platform::CommandNoWindow;
#[cfg(windows)]
use std::ffi::OsStr;
use std::io::Write;
#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;
use std::process::{Command, Stdio};
#[cfg(windows)]
use std::ptr;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

const AZURE_DEVOPS_RESOURCE: &str = "499b84ac-1321-427f-aa17-267ca6975798";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthSource {
    SavedPat,
    GitCredentialManager,
    AzureCli,
    None,
}

impl AuthSource {
    pub fn label(&self) -> &'static str {
        match self {
            Self::SavedPat if cfg!(target_os = "macos") => "Saved PAT (macOS Keychain)",
            Self::SavedPat => "Saved PAT (Windows Credential Manager)",
            Self::GitCredentialManager => "Git Credential Manager",
            Self::AzureCli => "Azure CLI (az)",
            Self::None => "Not authenticated",
        }
    }
}

#[derive(Clone, Debug)]
pub enum AzureAuth {
    Pat { token: String, source: AuthSource },
    Bearer { token: String, source: AuthSource },
    None,
}

impl AzureAuth {
    pub fn is_authenticated(&self) -> bool {
        !matches!(self, Self::None)
    }

    pub fn source(&self) -> AuthSource {
        match self {
            Self::Pat { source, .. } | Self::Bearer { source, .. } => source.clone(),
            Self::None => AuthSource::None,
        }
    }

    pub fn header_value(&self) -> Option<String> {
        match self {
            Self::Pat { token, .. } => {
                let raw = format!(":{token}");
                Some(format!("Basic {}", base64_encode(raw.as_bytes())))
            }
            Self::Bearer { token, .. } => Some(format!("Bearer {token}")),
            Self::None => None,
        }
    }
}

/// Resolve credentials for `repo` without prompting interactively.
pub fn resolve(repo: &AzureRepo) -> AzureAuth {
    if let Some(pat) = read_pat(&repo.host, &repo.org) {
        return AzureAuth::Pat { token: pat, source: AuthSource::SavedPat };
    }
    if let Some(auth) = git_credential_fill(repo) {
        return auth;
    }
    if repo.is_cloud
        && let Some(token) = az_cli_token()
    {
        return AzureAuth::Bearer { token, source: AuthSource::AzureCli };
    }
    AzureAuth::None
}

pub fn cred_target(host: &str, org: &str) -> String {
    format!("NightGit:azdo:{}/{}", host.trim().to_ascii_lowercase(), org.trim().to_ascii_lowercase())
}

pub fn has_saved_pat(host: &str, org: &str) -> bool {
    #[cfg(windows)]
    {
        read_pat(host, org).is_some()
    }
    // Looks for the item only: reading the secret may prompt the user, and the
    // settings window asks on every frame.
    #[cfg(target_os = "macos")]
    {
        use security_framework::item::{ItemClass, ItemSearchOptions};
        ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .service(&cred_target(host, org))
            .account(KEYCHAIN_ACCOUNT)
            .load_attributes(true)
            .search()
            .is_ok()
    }
}

// ---------------------------------------------------------------------------
// Windows Credential Manager (advapi32.dll)
// ---------------------------------------------------------------------------

#[cfg(windows)]
const CRED_TYPE_GENERIC: u32 = 1;
#[cfg(windows)]
const CRED_PERSIST_LOCAL_MACHINE: u32 = 2;

#[cfg(windows)]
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

#[cfg(windows)]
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

#[cfg(windows)]
fn wide_z(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
pub fn save_pat(host: &str, org: &str, pat: &str) -> Result<(), String> {
    let pat = pat.trim();
    if pat.is_empty() {
        return Err("PAT cannot be empty.".into());
    }
    let target = cred_target(host, org);
    let mut target_w = wide_z(&target);
    let mut user_w = wide_z("pat");
    let mut blob = pat.as_bytes().to_vec();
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
        Err(format!("Failed to save PAT: {}", std::io::Error::last_os_error()))
    }
}

#[cfg(windows)]
pub fn read_pat(host: &str, org: &str) -> Option<String> {
    let target = cred_target(host, org);
    let target_w = wide_z(&target);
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

#[cfg(windows)]
pub fn delete_pat(host: &str, org: &str) -> Result<(), String> {
    let target = cred_target(host, org);
    let target_w = wide_z(&target);
    let ok = unsafe { CredDeleteW(target_w.as_ptr(), CRED_TYPE_GENERIC, 0) };
    if ok != 0 {
        Ok(())
    } else {
        let err = std::io::Error::last_os_error();
        // ERROR_NOT_FOUND = 1168
        if err.raw_os_error() == Some(1168) {
            Ok(())
        } else {
            Err(format!("Failed to delete PAT: {err}"))
        }
    }
}

// ---------------------------------------------------------------------------
// macOS Keychain: a generic password with the target name as its service
// ---------------------------------------------------------------------------

#[cfg(target_os = "macos")]
const KEYCHAIN_ACCOUNT: &str = "pat";

#[cfg(target_os = "macos")]
pub fn save_pat(host: &str, org: &str, pat: &str) -> Result<(), String> {
    let pat = pat.trim();
    if pat.is_empty() {
        return Err("PAT cannot be empty.".into());
    }
    security_framework::passwords::set_generic_password(
        &cred_target(host, org),
        KEYCHAIN_ACCOUNT,
        pat.as_bytes(),
    )
    .map_err(|e| format!("Failed to save PAT: {e}"))
}

#[cfg(target_os = "macos")]
pub fn read_pat(host: &str, org: &str) -> Option<String> {
    let target = cred_target(host, org);
    let blob = security_framework::passwords::get_generic_password(&target, KEYCHAIN_ACCOUNT).ok()?;
    String::from_utf8(blob).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

#[cfg(target_os = "macos")]
pub fn delete_pat(host: &str, org: &str) -> Result<(), String> {
    const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
    let target = cred_target(host, org);
    match security_framework::passwords::delete_generic_password(&target, KEYCHAIN_ACCOUNT) {
        Err(e) if e.code() != ERR_SEC_ITEM_NOT_FOUND => Err(format!("Failed to delete PAT: {e}")),
        _ => Ok(()),
    }
}

// ---------------------------------------------------------------------------
// Git Credential Manager (`git credential fill`)
// ---------------------------------------------------------------------------

fn git_credential_fill(repo: &AzureRepo) -> Option<AzureAuth> {
    let mut cmd = Command::new("git");
    cmd.args(["credential", "fill"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .no_window();

    let mut child = cmd.spawn().ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let query = format!(
            "protocol=https\nhost={}\npath={}/{}/_git/{}\n\n",
            repo.host, repo.org, repo.project, repo.repo
        );
        let _ = stdin.write_all(query.as_bytes());
    }
    let out = child.wait_with_output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut password = None;
    for line in text.lines() {
        if let Some(val) = line.strip_prefix("password=") {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                password = Some(trimmed.to_string());
            }
        }
    }
    let token = password?;
    // JWT tokens from GCM Entra ID start with "eyJ"
    if token.starts_with("eyJ") {
        Some(AzureAuth::Bearer { token, source: AuthSource::GitCredentialManager })
    } else {
        Some(AzureAuth::Pat { token, source: AuthSource::GitCredentialManager })
    }
}

// ---------------------------------------------------------------------------
// Azure CLI (`az account get-access-token`)
// ---------------------------------------------------------------------------

static AZ_CACHE: OnceLock<Mutex<Option<(Instant, String)>>> = OnceLock::new();

fn az_cli_token() -> Option<String> {
    let cache = AZ_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some((ts, tok)) = guard.as_ref()
        && ts.elapsed() < Duration::from_secs(40 * 60)
    {
        return Some(tok.clone());
    }

    // `az` is a batch file on Windows and an executable script elsewhere.
    let mut az = if cfg!(windows) {
        let mut cmd = Command::new("cmd");
        cmd.args(["/c", "az"]);
        cmd
    } else {
        Command::new("az")
    };
    let out = az
        .args([
            "account",
            "get-access-token",
            "--resource",
            AZURE_DEVOPS_RESOURCE,
            "--query",
            "accessToken",
            "-o",
            "tsv",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .no_window()
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if token.is_empty() {
        return None;
    }
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), token.clone()));
    }
    Some(token)
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}
