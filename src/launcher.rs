//! Open a repository in external tools.
//!
//! The VS Code family is started through its GUI executable, not the `.cmd`
//! shim: no console flashes and the repository path never passes through cmd.
use std::path::Path;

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
            Self::Explorer => crate::platform::pick("Explorer", "Finder"),
        }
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
        .filter(|&t| matches!(t, Tool::Terminal | Tool::Explorer) || imp::find(t).is_some())
        .collect()
}

pub use imp::{open, open_file, reveal_in_explorer};

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::platform::CommandNoWindow;
    use std::ffi::{OsStr, OsString};
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};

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
            .env_remove("CLAUDECODE");
        cmd.no_window();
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

    pub(super) fn find(tool: Tool) -> Option<PathBuf> {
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
}

#[cfg(not(windows))]
mod imp {
    //! macOS: everything goes through `/usr/bin/open`, so paths are plain arguments and never
    //! pass through a shell. Only the Claude Code launcher script quotes a path, for `sh`.
    use super::*;
    use std::ffi::{OsStr, OsString};
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};

    const OPEN: &str = "/usr/bin/open";

    pub fn open(tool: Tool, repo: &Path) -> Result<(), String> {
        let repo = std::path::absolute(repo).map_err(|e| e.to_string())?;
        if !repo.is_dir() {
            return Err(format!("Folder not found: {}", repo.display()));
        }
        let missing = || format!("{} was not found on this computer.", tool.label());
        let fail = |e: String| format!("Cannot start {}: {e}", tool.label());
        match plan(tool, &repo, find(tool)).ok_or_else(missing)? {
            Launch::Open(args) => run_open(&args),
            Launch::ClaudeScript { claude } => {
                let script = write_claude_script(&claude, &repo).map_err(|e| e.to_string());
                script.and_then(|file| run_open(&["-a".into(), "Terminal".into(), file.into()]))
            }
        }
        .map_err(fail)
    }

    /// Open one file in an installed editor, otherwise reveal it in Finder. The file is
    /// never handed to `open` on its own, which would run scripts and programs.
    pub fn open_file(file: &Path) -> Result<(), String> {
        let file = std::path::absolute(file).map_err(|e| e.to_string())?;
        if !file.is_file() {
            return Err(format!("File not found: {}", file.display()));
        }
        let editors = [Tool::VsCode, Tool::Cursor, Tool::AntigravityIde, Tool::VsCodeInsiders];
        match editors.into_iter().find_map(find) {
            Some(app) => run_open(&["-a".into(), app.into(), file.into_os_string()]),
            None => run_open(&["-R".into(), file.into_os_string()]),
        }
        .map_err(|e| format!("Cannot open the file: {e}"))
    }

    /// Reveal a file or folder in Finder. If the target does not exist on disk (e.g. a deleted
    /// file), open its nearest existing ancestor folder.
    pub fn reveal_in_explorer(path: &Path) -> Result<(), String> {
        let abs = std::path::absolute(path).map_err(|e| e.to_string())?;
        let result = if abs.exists() {
            run_open(&["-R".into(), abs.into_os_string()])
        } else if let Some(dir) = abs.ancestors().skip(1).find(|p| p.is_dir()) {
            run_open(&["-a".into(), "Finder".into(), dir.into()])
        } else {
            return Err(format!("Path not found: {}", abs.display()));
        };
        result.map_err(|e| format!("Cannot open Finder: {e}"))
    }

    /// What to run; separate from running it so that it can be tested.
    #[derive(Debug, PartialEq)]
    enum Launch {
        /// Arguments of `/usr/bin/open`.
        Open(Vec<OsString>),
        /// Claude Code in a new Terminal window.
        ClaudeScript { claude: PathBuf },
    }

    fn plan(tool: Tool, repo: &Path, found: Option<PathBuf>) -> Option<Launch> {
        let args = |list: &[OsString]| Launch::Open(list.to_vec());
        Some(match tool {
            Tool::VsCode | Tool::VsCodeInsiders | Tool::Cursor | Tool::AntigravityIde => {
                args(&["-a".into(), found?.into(), repo.into()])
            }
            // The Antigravity agent app takes no folder argument, so it is just started.
            Tool::Antigravity => args(&["-a".into(), found?.into()]),
            Tool::ClaudeCode => Launch::ClaudeScript { claude: found? },
            Tool::Terminal => args(&["-a".into(), "Terminal".into(), repo.into()]),
            // A folder that looks like an app bundle would be launched, so it is only revealed.
            Tool::Explorer if repo.join("Contents").is_dir() => args(&["-R".into(), repo.into()]),
            Tool::Explorer => args(&["-a".into(), "Finder".into(), repo.into()]),
        })
    }

    fn run_open(args: &[OsString]) -> Result<(), String> {
        let out = Command::new(OPEN)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            // Inherited when NightGit itself is started from an editor or an agent.
            .env_remove("ELECTRON_RUN_AS_NODE")
            .env_remove("CLAUDECODE")
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
        }
    }

    /// Single quotes for `sh`: nothing inside is special except the quote itself.
    fn sh_quote(s: &OsStr) -> Vec<u8> {
        let mut out = vec![b'\''];
        for &b in s.as_bytes() {
            if b == b'\'' {
                out.extend_from_slice(b"'\\''");
            } else {
                out.push(b);
            }
        }
        out.push(b'\'');
        out
    }

    fn claude_script(claude: &Path, repo: &Path) -> Vec<u8> {
        let mut script = b"#!/bin/sh\nrm -f \"$0\"\nunset CLAUDECODE ELECTRON_RUN_AS_NODE\ncd ".to_vec();
        script.extend(sh_quote(repo.as_os_str()));
        script.extend_from_slice(b" || exit 1\nexec ");
        script.extend(sh_quote(claude.as_os_str()));
        script.push(b'\n');
        script
    }

    /// A one-shot .command file that Terminal runs; it deletes itself first thing.
    fn write_claude_script(claude: &Path, repo: &Path) -> std::io::Result<OsString> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let file = std::env::temp_dir().join(format!("nightgit-claude-{}-{stamp}.command", std::process::id()));
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o700)
            .open(&file)?
            .write_all(&claude_script(claude, repo))?;
        Ok(file.into_os_string())
    }

    fn home() -> Option<PathBuf> {
        std::env::var_os("HOME").filter(|v| !v.is_empty()).map(PathBuf::from)
    }

    fn on_path(name: &str) -> Option<PathBuf> {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            // Relative entries would depend on the current folder.
            .filter(|d| d.is_absolute())
            .map(|d| d.join(name))
            .find(|p| p.is_file())
    }

    fn app(bundle: &str) -> Option<PathBuf> {
        let dirs = [Some(PathBuf::from("/Applications")), home().map(|h| h.join("Applications"))];
        dirs.into_iter().flatten().map(|d| d.join(bundle)).find(|p| p.is_dir())
    }

    pub(super) fn find(tool: Tool) -> Option<PathBuf> {
        match tool {
            Tool::VsCode => app("Visual Studio Code.app"),
            Tool::VsCodeInsiders => app("Visual Studio Code - Insiders.app"),
            Tool::Cursor => app("Cursor.app"),
            Tool::Antigravity => app("Antigravity.app"),
            Tool::AntigravityIde => app("Antigravity IDE.app"),
            Tool::ClaudeCode => on_path("claude").or_else(|| {
                let home = home()?;
                [".local/bin/claude", ".claude/local/claude"]
                    .into_iter()
                    .map(|p| home.join(p))
                    .find(|p| p.is_file())
            }),
            Tool::Terminal | Tool::Explorer => None,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::unix::ffi::OsStringExt;

        fn os(list: &[&str]) -> Vec<OsString> {
            list.iter().map(OsString::from).collect()
        }

        #[test]
        fn editors_get_the_path_as_one_argument() {
            let repo = Path::new("/tmp/a b & calc;x/žluť");
            let app = PathBuf::from("/Applications/Visual Studio Code.app");
            assert_eq!(
                plan(Tool::VsCode, repo, Some(app.clone())),
                Some(Launch::Open(vec![
                    "-a".into(),
                    app.clone().into(),
                    repo.into()
                ]))
            );
            assert_eq!(plan(Tool::VsCode, repo, None), None);
            assert_eq!(
                plan(Tool::Antigravity, repo, Some(app.clone())),
                Some(Launch::Open(vec!["-a".into(), app.into()]))
            );
        }

        #[test]
        fn terminal_and_finder() {
            let repo = Path::new("/tmp/a & b;c");
            assert_eq!(
                plan(Tool::Terminal, repo, None),
                Some(Launch::Open(vec!["-a".into(), "Terminal".into(), repo.into()]))
            );
            assert_eq!(
                plan(Tool::Explorer, repo, None),
                Some(Launch::Open(os(&["-a", "Finder", "/tmp/a & b;c"])))
            );
            let claude = PathBuf::from("/Users/u/.local/bin/claude");
            assert_eq!(
                plan(Tool::ClaudeCode, repo, Some(claude.clone())),
                Some(Launch::ClaudeScript { claude })
            );
        }

        #[test]
        fn script_quoting_round_trips_through_sh() {
            for text in ["/tmp/a b", "it's & \"x\"; $(echo hi) `id`", "žluť\\n*?"] {
                let mut script = b"printf %s ".to_vec();
                script.extend(sh_quote(OsStr::new(text)));
                let out = Command::new("/bin/sh").arg("-c").arg(OsString::from_vec(script)).output().unwrap();
                assert_eq!(out.stdout, text.as_bytes());
            }
            let script = claude_script(Path::new("/c/claude"), Path::new("/r/it's"));
            assert!(script.ends_with(b"cd '/r/it'\\''s' || exit 1\nexec '/c/claude'\n"));
        }

        #[test]
        fn detection_runs() {
            // Informational; depends on the machine. Nothing is started.
            for t in available() {
                println!("{}: {:?}", t.label(), find(t));
            }
        }
    }
}
