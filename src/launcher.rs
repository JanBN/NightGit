//! Open a repository in external tools.
//!
//! The VS Code family is started through its GUI executable, not the `.cmd`
//! shim: no console flashes and the repository path never passes through cmd.
use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    VsCode,
    VsCodeInsiders,
    Cursor,
    Antigravity,
    AntigravityIde,
    ClaudeCode,
    Terminal,
    Explorer,
}

impl Tool {
    pub fn label(self) -> &'static str {
        match self {
            Self::VsCode => "VS Code",
            Self::VsCodeInsiders => "VS Code Insiders",
            Self::Cursor => "Cursor",
            Self::Antigravity => "Antigravity",
            Self::AntigravityIde => "Antigravity IDE",
            Self::ClaudeCode => "Claude Code",
            Self::Terminal => "Terminal",
            Self::Explorer => "Explorer",
        }
    }

    pub fn is_editor(self) -> bool {
        matches!(
            self,
            Self::VsCode | Self::VsCodeInsiders | Self::Cursor | Self::Antigravity | Self::AntigravityIde
        )
    }
}

const ALL: [Tool; 8] = [
    Tool::VsCode,
    Tool::VsCodeInsiders,
    Tool::Cursor,
    Tool::Antigravity,
    Tool::AntigravityIde,
    Tool::ClaudeCode,
    Tool::Terminal,
    Tool::Explorer,
];

/// Tools actually installed on this machine.
pub fn available() -> Vec<Tool> {
    ALL.into_iter()
        .filter(|&t| matches!(t, Tool::Terminal | Tool::Explorer) || find(t).is_some())
        .collect()
}

pub fn open(tool: Tool, repo: &Path) -> Result<(), String> {
    // absolute() also turns '/' into '\', which explorer and wt need.
    let repo = std::path::absolute(repo).map_err(|e| e.to_string())?;
    if !repo.is_dir() {
        return Err(format!("Folder not found: {}", repo.display()));
    }
    let missing = || format!("{} was not found on this computer.", tool.label());
    match plan(tool, &repo, find(tool), find_wt()).ok_or_else(missing)? {
        Launch::Process { program, args } => spawn(&program, &args),
        Launch::Shell { verb, file, dir } => shell_execute(verb, &file, &dir),
    }
    .map_err(|e| format!("Cannot start {}: {e}", tool.label()))
}

pub fn open_path(tool: Tool, path: &Path) -> Result<(), String> {
    let abs = std::path::absolute(path).map_err(|e| e.to_string())?;
    if !abs.exists() {
        return Err(format!("Path not found: {}", abs.display()));
    }
    let missing = || format!("{} was not found on this computer.", tool.label());
    match plan(tool, &abs, find(tool), find_wt()).ok_or_else(missing)? {
        Launch::Process { program, args } => spawn(&program, &args),
        Launch::Shell { verb, file, dir } => shell_execute(verb, &file, &dir),
    }
    .map_err(|e| format!("Cannot start {}: {e}", tool.label()))
}

/// Open one file in an installed editor, otherwise reveal it in Explorer. The file is
/// never handed to the shell to "open", which would run scripts and programs.
pub fn open_file(file: &Path) -> Result<(), String> {
    let file = std::path::absolute(file).map_err(|e| e.to_string())?;
    if !file.is_file() {
        return Err(format!("File not found: {}", file.display()));
    }
    let editors = [Tool::VsCode, Tool::Cursor, Tool::AntigravityIde, Tool::VsCodeInsiders];
    match editors.into_iter().find_map(find) {
        Some(editor) => spawn(&editor, &[file.into_os_string()]),
        None => reveal_abs(&file),
    }
    .map_err(|e| format!("Cannot open the file: {e}"))
}

/// Reveal a file or folder in Windows File Explorer. If the target does not
/// exist on disk (e.g. a deleted file), open its nearest existing ancestor folder.
pub fn reveal_in_explorer(path: &Path) -> Result<(), String> {
    let abs = std::path::absolute(path).map_err(|e| e.to_string())?;
    if abs.exists() {
        reveal_abs(&abs).map_err(|e| format!("Cannot open File Explorer: {e}"))
    } else if let Some(dir) = abs.ancestors().skip(1).find(|p| p.is_dir()) {
        shell_execute("explore", dir, dir).map_err(|e| format!("Cannot open File Explorer: {e}"))
    } else {
        Err(format!("Path not found: {}", abs.display()))
    }
}

fn reveal_abs(path: &Path) -> std::io::Result<()> {
    let mut select = OsString::from("/select,");
    select.push(path);
    let explorer = env_dir("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    spawn(&explorer.join("explorer.exe"), &[select])
}

/// What to start; separate from starting it so that it can be tested.
#[derive(Debug, PartialEq)]
enum Launch {
    Process { program: PathBuf, args: Vec<OsString> },
    /// ShellExecute: gives console programs their own working console.
    Shell { verb: &'static str, file: PathBuf, dir: PathBuf },
}

fn plan(tool: Tool, repo: &Path, exe: Option<PathBuf>, wt: Option<PathBuf>) -> Option<Launch> {
    let shell = |file| Launch::Shell { verb: "open", file, dir: repo.to_path_buf() };
    Some(match tool {
        Tool::VsCode | Tool::VsCodeInsiders | Tool::Cursor | Tool::AntigravityIde => {
            Launch::Process { program: exe?, args: vec![repo.into()] }
        }
        // The Antigravity agent app takes no folder argument (its main process
        // only reads deep links and --ssh-host), so it is just started.
        Tool::Antigravity => Launch::Process { program: exe?, args: Vec::new() },
        Tool::ClaudeCode => {
            let claude = exe?;
            let is_exe = claude.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"));
            match wt {
                Some(program) => {
                    let mut args = wt_in(repo);
                    // An npm style claude.cmd needs cmd. Its full path is used so
                    // that a claude.cmd inside the repository cannot take over.
                    if !is_exe {
                        args.extend([comspec().into(), "/d".into(), "/k".into()]);
                    }
                    args.push(wt_escape(claude.as_os_str()));
                    Launch::Process { program, args }
                }
                None => shell(claude),
            }
        }
        Tool::Terminal => match wt {
            Some(program) => Launch::Process { program, args: wt_in(repo) },
            None => shell(comspec()),
        },
        Tool::Explorer => {
            Launch::Shell { verb: "explore", file: repo.to_path_buf(), dir: repo.to_path_buf() }
        }
    })
}

fn wt_in(repo: &Path) -> Vec<OsString> {
    vec!["-d".into(), wt_escape(repo.as_os_str())]
}

/// Windows Terminal splits its command line at ';' unless escaped.
fn wt_escape(s: &OsStr) -> OsString {
    match s.to_str() {
        Some(t) if t.contains(';') => t.replace(';', r"\;").into(),
        _ => s.to_os_string(),
    }
}

fn comspec() -> PathBuf {
    env_dir("ComSpec").unwrap_or_else(|| r"C:\Windows\System32\cmd.exe".into())
}

fn spawn(program: &Path, args: &[OsString]) -> std::io::Result<()> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // Inherited when NightGit itself is started from an editor or an agent.
        .env_remove("ELECTRON_RUN_AS_NODE")
        .env_remove("CLAUDECODE")
        .creation_flags(CREATE_NO_WINDOW);
    // Do not keep the repository folder locked by the editor's working directory.
    if let Some(dir) = program.parent() {
        cmd.current_dir(dir);
    }
    cmd.spawn().map(drop)
}

fn shell_execute(verb: &str, file: &Path, dir: &Path) -> std::io::Result<()> {
    #[link(name = "shell32", kind = "raw-dylib")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: *mut core::ffi::c_void,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> isize;
    }
    const SW_SHOWNORMAL: i32 = 1;
    let wide = |s: &OsStr| s.encode_wide().chain([0]).collect::<Vec<u16>>();
    let (verb, file, dir) = (wide(verb.as_ref()), wide(file.as_os_str()), wide(dir.as_os_str()));
    // SAFETY: all strings are NUL terminated and outlive the call.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            dir.as_ptr(),
            SW_SHOWNORMAL,
        )
    };
    // Values up to 32 are error codes.
    if result > 32 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        // Relative entries would depend on the current folder.
        .filter(|d| d.is_absolute())
        .map(|d| d.join(name))
        .find(|p| exists(p))
}

/// Also true for Store app aliases (wt.exe), which `is_file` cannot follow.
fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| !m.is_dir())
}

fn existing(base: &str, rest: &str) -> Option<PathBuf> {
    Some(env_dir(base)?.join(rest)).filter(|p| exists(p))
}

fn find_wt() -> Option<PathBuf> {
    on_path("wt.exe").or_else(|| existing("LOCALAPPDATA", r"Microsoft\WindowsApps\wt.exe"))
}

fn find(tool: Tool) -> Option<PathBuf> {
    // (install folder, executable, (PATH shim, levels from the shim up to the install folder))
    match tool {
        Tool::VsCode => editor("Microsoft VS Code", "Code.exe", Some(("code.cmd", 2))),
        Tool::VsCodeInsiders => editor(
            "Microsoft VS Code Insiders",
            "Code - Insiders.exe",
            Some(("code-insiders.cmd", 2)),
        ),
        Tool::Cursor => editor("cursor", "Cursor.exe", Some(("cursor.cmd", 4))),
        Tool::Antigravity => editor("Antigravity", "Antigravity.exe", None),
        Tool::AntigravityIde => {
            editor("Antigravity IDE", "Antigravity IDE.exe", Some(("antigravity-ide.cmd", 2)))
        }
        Tool::ClaudeCode => find_claude(),
        Tool::Terminal | Tool::Explorer => None,
    }
}

fn editor(folder: &str, exe: &str, shim: Option<(&str, usize)>) -> Option<PathBuf> {
    let installs = [
        env_dir("LOCALAPPDATA").map(|d| d.join("Programs")),
        env_dir("ProgramFiles"),
        env_dir("ProgramFiles(x86)"),
    ];
    installs
        .into_iter()
        .flatten()
        .map(|d| d.join(folder).join(exe))
        .find(|p| p.is_file())
        .or_else(|| {
            // Custom install location: follow the shim on PATH to its executable.
            let (name, levels) = shim?;
            Some(on_path(name)?.ancestors().nth(levels)?.join(exe)).filter(|p| p.is_file())
        })
}

fn find_claude() -> Option<PathBuf> {
    on_path("claude.exe")
        .or_else(|| existing("USERPROFILE", r".local\bin\claude.exe"))
        .or_else(|| on_path("claude.cmd"))
        .or_else(|| existing("APPDATA", r"npm\claude.cmd"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editors_get_the_path_as_one_argument() {
        let repo = Path::new(r"C:\a b & calc;x\žluť");
        let exe = PathBuf::from(r"C:\p\Code.exe");
        assert_eq!(
            plan(Tool::VsCode, repo, Some(exe.clone()), None),
            Some(Launch::Process { program: exe.clone(), args: vec![repo.into()] })
        );
        assert_eq!(plan(Tool::VsCode, repo, None, None), None);
        assert_eq!(
            plan(Tool::Antigravity, repo, Some(exe.clone()), None),
            Some(Launch::Process { program: exe, args: vec![] })
        );
    }

    #[test]
    fn terminals() {
        let repo = Path::new(r"C:\a & b;c");
        let wt = PathBuf::from("wt.exe");
        let claude = PathBuf::from(r"C:\u\.local\bin\claude.exe");
        assert_eq!(
            plan(Tool::ClaudeCode, repo, Some(claude.clone()), Some(wt.clone())),
            Some(Launch::Process {
                program: wt.clone(),
                args: vec!["-d".into(), r"C:\a & b\;c".into(), claude.clone().into()],
            })
        );
        assert_eq!(
            plan(Tool::ClaudeCode, repo, Some(claude.clone()), None),
            Some(Launch::Shell { verb: "open", file: claude, dir: repo.into() })
        );
        let Some(Launch::Process { args, .. }) =
            plan(Tool::ClaudeCode, repo, Some(r"C:\n\claude.cmd".into()), Some(wt))
        else {
            panic!()
        };
        assert_eq!(args[3..], ["/d", "/k", r"C:\n\claude.cmd"].map(OsString::from));
    }

    #[test]
    fn detection_runs() {
        // Informational; depends on the machine. Nothing is started.
        for t in available() {
            println!("{}: {:?}", t.label(), find(t));
        }
        println!("wt: {:?}", find_wt());
    }
}
