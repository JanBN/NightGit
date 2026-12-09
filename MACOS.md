# NightGit na macOS

Návod krok za krokom. Všetky príkazy sa kopírujú do aplikácie **Terminál**.

## 1. Stiahnuť a spustiť

Ak Mac nemá nič nainštalované, najprv nainštaluj Command Line Tools (kompilátor + git). Otvorí sa okno, klikni *Inštalovať* a počkaj, kým skončí:

```sh
xcode-select --install
```

Potom stiahni vetvu `macos` a spusti jediný skript:

```sh
git clone -b macos https://github.com/JanBN/NightGit.git
```

```sh
cd NightGit
```

```sh
bash scripts/macos/run.sh
```

Skript skontroluje, čo chýba (Rust vie sám nainštalovať, opýta sa `y/N`), postaví aplikáciu pre tento Mac a spustí ju ako `dist/NightGit.app`. Prvý build trvá niekoľko minút (5 až 15), ďalšie sú rýchle.

Užitočné:

- `bash scripts/macos/run.sh --logs` spustí aplikáciu v termináli, takže vidíš chyby a pády
- `bash scripts/macos/run.sh ~/cesta/k/repozitaru` otvorí rovno daný repozitár

## 2. Čo vyskúšať

- [ ] Aplikácia sa spustí, má ikonu v Docku a v Cmd+Tab, text je ostrý (Retina)
- [ ] Otvoriť repozitár (aj z `~/Documents` alebo `~/Desktop`; macOS sa môže opýtať na povolenie priečinka, povoľ)
- [ ] História, graf commitov, diff, vyhľadávanie
- [ ] Stage / unstage, commit, amend
- [ ] Fetch, pull, push
- [ ] Skratky s `Cmd`: Cmd+K (paleta príkazov), Cmd+P (rýchle otvorenie súboru), Cmd+C / Cmd+V / Cmd+A v textových poliach, Cmd+Q ukončí
- [ ] Posúvanie trackpadom, zoom UI, svetlá / tmavá / systémová téma
- [ ] Nastavenia sa po reštarte zachovajú (`~/Library/Application Support/NightGit`)
- [ ] Token (GitHub / Azure DevOps) uložený v Settings sa po reštarte načíta (Keychain; po novom builde sa môže macOS opýtať na heslo, to je normálne, appka je podpísaná ad-hoc)
- [ ] Otvorenie repozitára v Termináli, Finderi, VS Code a pod.; otvorenie odkazu v prehliadači
- [ ] GitHub / Azure integrácia pri appke spustenej z Finderu alebo Docku (tá nevidí rovnaké `PATH` ako Terminál, takže `gh` z Homebrew nemusí byť nájdený)
- [ ] Reštart po zatvorení okna, aplikácia sa dá ukončiť bez zamrznutia

Čo nefunguje, zapíš aj s textom z `--logs`.

## 3. Zostaviť DMG

```sh
bash scripts/macos/build.sh
```

Výsledok je `dist/NightGit-<verzia>-macos-universal.dmg` (Apple Silicon aj Intel v jednom, trvá približne dvojnásobne dlhšie). Len pre tento Mac a rýchlejšie: `bash scripts/macos/build.sh --native`.

## 4. Vydať release

Najprv `git status` musí byť čistý a všetko commitnuté a pushnuté na vetve `macos`.

Skript vyžaduje GitHub CLI (`gh`). Ak ho nemáš:

```sh
brew install gh && gh auth login
```

(bez Homebrew: <https://cli.github.com>; pri `gh auth login` odpovedz *Yes* na prihlásenie gitu). Bez `gh` sa skript opýta, či má pokračovať a DMG nahráš ručne na webe.

Potom:

```sh
bash scripts/macos/release.sh
```

Predvolene zvýši minor verziu (0.1.0 → 0.2.0; tag `v0.1.0` bol len Windows). Iné možnosti: `patch`, `major`, `nobump`.

Skript najprv skontroluje všetko, čo vie (čistý strom, prihlásenie, existujúci tag), vypíše plán a opýta sa. Potom v dočasnom pracovnom priečinku zlúči `macos` do `master`, zmení verziu v `Cargo.toml`, `Cargo.lock` a `CHANGELOG.md`, spustí testy a postaví DMG. **Pred odoslaním sa opýta ešte raz**, DMG môžeš medzitým vyskúšať. Až po tvojom `y` pushne `master`, `macos` a tag a vytvorí GitHub release s DMG. Ak čokoľvek zlyhá pred pushom, repozitár ostane nezmenený. Pri konflikte pri zlúčení skript skončí; spusti `git merge origin/master`, vyrieš konflikty, commitni a skús znova.

Release je verejný. Windows `NightGit.exe` môžeš dodatočne pridať: `gh release upload vX.Y.Z dist/NightGit.exe`.

## 5. Gatekeeper (pri stiahnutej aplikácii)

Aplikácia je podpísaná len ad-hoc a nie je notarizovaná. Ktokoľvek ju stiahne z internetu (aj z GitHub release), dostane od macOS hlásenie, že ju nemožno otvoriť alebo že je poškodená. Riešenie:

- System Settings → Privacy & Security → posuň dole → **Open Anyway** (zobrazí sa po prvom neúspešnom pokuse o otvorenie), alebo
- v Termináli:

```sh
xattr -dr com.apple.quarantine /Applications/NightGit.app
```

Aplikácia postavená priamo na tom istom Macu cez `run.sh` túto blokádu nemá.

## 6. Keď niečo nejde

| Problém | Riešenie |
| --- | --- |
| `xcode-select: error` alebo „invalid active developer path“ | `xcode-select --install`, po dokončení znova spusti skript |
| Kompilátor nejde, hlási licenciu | `sudo xcodebuild -license` |
| `cargo: command not found` po inštalácii Rustu | otvor nové okno Terminálu, alebo `source "$HOME/.cargo/env"` |
| Rust je starý (treba 1.96+) | `rustup update stable`; ak je Rust z Homebrew: `brew upgrade rust` |
| Appka sa nespustí, nič sa nezobrazí | `bash scripts/macos/run.sh --logs` a pozri chybu |
| `hdiutil: create failed - Resource busy` | skús znova; skript to sám opakuje 3x |
| Build padá s chybou v Rust kóde | pošli výpis; vetva `macos` sa dá overiť aj na GitHube v záložke Actions (workflow *macOS*) |
| Pád po zmene vetvy / verzie | `rm -rf target dist` a spusti `run.sh` znova |
| `release.sh`: „test push failed“ | prihlás sa: `gh auth login`, alebo `gh auth setup-git` |
| `release.sh`: tag už existuje | zvoľ inú úroveň: `release.sh patch` alebo `major` |

Všetky skripty sú v `scripts/macos/`, GitHub workflow (CI na macOS) je v `scripts/macos/github-workflow-macos.yml` – na zapnutie ho skopíruj do `.github/workflows/macos.yml` (push cez token bez scope `workflow` ho odmietne).
