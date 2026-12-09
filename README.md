# NightGit

**A totally vibe coded, blazingly fast™ git client written in Rust. Built in one night.** 🌙🦀

A native desktop GUI for Windows and macOS, built with [egui](https://github.com/emilk/egui). No Electron, no web view, just your system `git` and a lot of prompting.

![NightGit in light and dark theme](docs/screenshot.png)

## Features

**History**
- Commit graph with branches, tags and remotes, virtualized so only visible rows get painted
- Search commits, filter by branch or author
- Cherry-pick, revert, reset (soft / mixed / hard), tag and branch from any commit
- File history, blame and reflog

**Changes and commits**
- Stage, unstage and discard whole files, hunks or single lines
- Side-by-side or inline diffs with syntax highlighting, in preview or permanent tabs
- Amend, undo last commit, commit templates and type prefixes (`feat:`, `fix:` …)

**Branches, merging and friends**
- Create, rename, delete, compare and track branches
- Merge with conflict preview, and a built-in conflict editor
- Interactive rebase without ever opening a text editor
- Stashes, worktrees, submodules and remotes
- Fetch, pull, push and force push with lease

**Many repositories at once**
- Sidebar with groups, favorites, sorting and drag-and-drop
- Pinnable, colored repository tabs
- *Fetch all* / *Pull all* with a per-repository summary
- Scan a folder to add every repository in it

**GitHub and Azure DevOps**
- GitHub: pull requests (comment, reply, merge), Actions runs and issues
- Azure DevOps: pull requests, pipelines and work items
- Create a branch from an issue or work item in one click
- GitHub Enterprise and Azure DevOps Server hosts are supported

**Quality of life**
- Light, dark and system theme, UI zoom and compact density
- Command palette (`Ctrl+K`), quick file open (`Ctrl+P`), rebindable shortcuts (`Cmd` instead of `Ctrl` on macOS)
- Open a repository in VS Code, Cursor, Antigravity, Claude Code, Terminal or Explorer
- Git activity console, so you can see what it actually runs

## Requirements

- Windows 10 or newer, or macOS 11 or newer (Apple Silicon or Intel); Linux is not supported, see [below](#macos-and-linux)
- [Git](https://git-scm.com/download/win) available on `PATH` (on macOS it comes with the Xcode Command Line Tools)
- [Rust](https://rustup.rs) 1.96 or newer, to build it

## Build

```powershell
git clone https://github.com/JanBN/NightGit.git
```

```powershell
cd NightGit
```

```powershell
.\build.bat nobump
```

The result is `dist\NightGit.exe`, a single executable you can put anywhere.

Or use Cargo directly:

```powershell
cargo run --release
```

You can pass a repository path to open it right away:

```powershell
.\dist\NightGit.exe C:\path\to\repo
```

### macOS and Linux

> **macOS is new and unsigned.** It builds and runs on Apple Silicon and Intel, but it has had far less testing than Windows, and the app is not notarized by Apple. **Linux is still not supported.**

On macOS:

- Settings live in `~/Library/Application Support/NightGit`
- Tokens saved in Settings are stored in the macOS Keychain
- Shortcuts use `Cmd` instead of `Ctrl`

You need the Xcode Command Line Tools (`xcode-select --install`) and [Rust](https://rustup.rs) 1.96 or newer. One command checks that, offers to install what is missing, then builds and starts the app:

```sh
bash scripts/macos/run.sh
```

To build a disk image for Apple Silicon and Intel (`dist/NightGit-<version>-macos-universal.dmg`):

```sh
bash scripts/macos/build.sh
```

Because the app is only ad-hoc signed, macOS blocks a downloaded copy at first. Open it via System Settings → Privacy & Security → *Open Anyway*, or run `xattr -dr com.apple.quarantine /Applications/NightGit.app`. Details, a test checklist and troubleshooting (in Slovak): [MACOS.md](MACOS.md).

On Linux, the UI toolkit is cross-platform, but nobody has ported the rest yet.

### Versioning

The version lives in one place, `version` in `Cargo.toml`, and is shown at the bottom of Settings. Changes are listed in [CHANGELOG.md](CHANGELOG.md).

| Command | Version change |
| --- | --- |
| `build.bat` | patch: 0.1.0 → 0.1.1 |
| `build.bat minor` | minor: 0.1.3 → 0.2.0 |
| `build.bat major` | major: 0.4.2 → 1.0.0 |
| `build.bat nobump` | none |

A failed build leaves the version unchanged. To release, update the changelog, commit, and tag the commit `vX.Y.Z`.

On macOS, `bash scripts/macos/release.sh [minor|patch|major|nobump]` (default `minor`) does all of that: it bumps the version, tests, builds the DMG, merges into `master`, tags, pushes and creates the GitHub release. It asks before anything is pushed.

### Tests

```powershell
cargo test
```

The git tests run against throwaway repositories in the temp folder. Set `NIGHTGIT_TEST_DIR` to put them somewhere else.

## Signing in to GitHub / Azure DevOps

Local git features need no account. For the integrations, NightGit uses the first credential it finds:

| Service | Sources |
| --- | --- |
| GitHub | Token saved in Settings, GitHub CLI (`gh`), Git Credential Manager |
| Azure DevOps | PAT saved in Settings, Git Credential Manager, Azure CLI (`az`) |

Tokens saved in Settings are stored in Windows Credential Manager, or in the Keychain on macOS.

## Where settings live

Settings are stored in `%APPDATA%\NightGit` on Windows and in `~/Library/Application Support/NightGit` on macOS. Set `NIGHTGIT_CONFIG_DIR` to use a different folder.

Commit author avatars are looked up on Gravatar and GitHub and cached on disk.

## Disclaimer

This project is vibe coded. It runs real git commands on your real repositories, so push your work before you try anything adventurous.

## License

[MIT](LICENSE)
