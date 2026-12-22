# Branch Propagation Log
Branch tags: #branch/main #branch/release-microsoft-store #branch/integration-cuda #branch/integration-combined

Small rolling log of `main` commits propagated into non-`main` release branches.

Rules:
- Keep newest entries first.
- Keep only last 10 entries.
- Use one row per branch propagation event.
- On new entry #11, remove the oldest row.
- Keep issue notes very short.
- After a successful propagation, mirror the same new row in both `main` and the target branch worktree copy of this file.

| Propagation Date | Target Branch | Main SHA | Main Message | Branch SHA | Branch Message | Issues |
| --- | --- | --- | --- | --- | --- | --- |
| 2026-12-22 | `release/microsoft-store` | `283dbba4b` | fix(stt): label the ${current_app} prompt variable as "Current application" | `551d40ed8` | fix(stt): label the ${current_app} prompt variable as "Current application" | Clean pick. Source identical to main. No Store-side build/tests. |
| 2026-12-22 | `release/microsoft-store` | `98846d397` | feat(stt): add the Antigravity route, prompt variables and a stronger prompt for audio LLMs | `5fa479e1d` | feat(stt): add the Antigravity route, prompt variables and a stronger prompt for audio LLMs | README, zh README and code-notes hunks excluded; CLI-SPEECH-TO-TEXT.md hunk included. Source identical to main. No Store-side build/tests. |
| 2026-12-22 | `release/microsoft-store` | `906e87078` | feat(stt): add Gemini 4 Neon and Gemini Helium cloud transcription | `bcb4375c6` | feat(stt): add Gemini 4 Neon and Gemini Helium cloud transcription | Docs 21615dcf5, README, zh README and code-notes hunks excluded; CLI-SPEECH-TO-TEXT.md hunk included. Source identical to main. No Store-side build/tests. |
| 2026-12-22 | `release/microsoft-store` | `b56669b3a` | chore: bump version to 1.0.65 | `a4d269b57` | chore: bump version to 1.0.65 | Nine ordered picks 23d3c581a..b56669b3a -> 938387c61..a4d269b57. Code-notes, help-sections, SmartScreen docs and main release notes excluded. Store lock changed only the app version. Source and bindings identical to main. TypeScript and 109 settings tests passed on both, no app build. |
| 2026-12-20 | `release/microsoft-store` | `556441ac1` | chore: bump version to 1.0.64 | `4ece21850` | chore: bump version to 1.0.64 | v1.0.63..1789a0148 shared source and dependency changes grouped in 2dac10808. Store lock resolved separately. Packaging preserved. Docs, workflows, scripts, Nix and main release notes excluded. Source parity reviewed, no local builds. |
| 2026-12-18 | `release/microsoft-store` | `48cfd3cd2` | chore: bump version to 1.0.63 | `b44b53647` | chore: bump version to 1.0.63 | Astra/history already through 92d2c2c8b. CLI and activity 02e9d1e55..9af13cc87 to cb94d86cd..785cb2f46. Store lock updated independently. Main release notes excluded. |
| 2026-12-16 | `release/microsoft-store` | `d9464a932` | chore: bump version to 1.0.62 | `f181e8e80` | chore: bump version to 1.0.62 | a452f34f7 -> b208e917b (CLI doc conflict skipped, then CLI-SPEECH-TO-TEXT.md synced to main in f2de8a5b0 by user approval); bump with release-notes/main.md excluded. Source identical to main. No Store-side build/tests. |
| 2026-12-16 | `release/microsoft-store` | `b1231ac8b` | docs: restore the Chinese README under docs/zh-CN and link it from README | `3868f2f08` | i18n(zh): use the polite 您 form consistently | 9 ordered picks f3adcdf25..289550aef -> fa59b6ba2..3868f2f08; CI 469a074ef, README/zh README docs and CLI doc hunk excluded. Clean picks; source identical to main. No Store-side build/tests. |
| 2026-12-15 | `release/microsoft-store` | `e8cde474b` | feat(notes): add experimental voice Notes, off by default | `fde12b535` | feat(notes): add experimental voice Notes, off by default | 15 ordered picks 58c196eb4..e8cde474b -> 4649099cf..fde12b535; docs 3ec9e481e and code-notes.md hunk excluded. Clean picks otherwise; source identical to main; Cargo.lock untouched. No Store-side build/tests. |
| 2026-12-08 | `release/microsoft-store` | `a319f5745` | chore: bump version to 1.0.60 | `a155d93cb` | chore: bump version to 1.0.60 | 25 ordered picks d3dfd8561..5363d56ba (incl. regenerated bindings, identical) + DPDFNet-4 smoke test feb0ed94a + bump incl. DPDFNet-4, mic stall recovery, Whisper chunking, plaintext keys (hidden on Store); docs f17bde0f4/86fe855e6/d9c9e6844 excluded; 1a2bcf8da kept (i18n only). Clean picks; source identical to main. DPDFNet lock hunk (root deps ort, tempfile) kept. No Store-side build/tests. |

Entry template:

`| YYYY-MM-DD | target-branch | 'main_sha' | main message | 'branch_sha' | branch message | short issue note |`
