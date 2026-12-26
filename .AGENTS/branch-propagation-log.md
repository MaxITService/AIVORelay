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
| 2026-12-26 | `release/microsoft-store` | `308cd4b9e` | feat(settings): explain memory savings and WebView tradeoffs inline | `1cdeb8de8` | feat(settings): explain memory savings and WebView tradeoffs inline | Codex 1ee0f493b to b3fbfbc81. Main-only dev runner e13d30845 excluded. Shared sources match. No Store build or tests. |
| 2026-12-26 | `release/microsoft-store` | `c05ba9060` | fix(overlay): keep preview controls in sync across settings navigation | `87f6ccbaa` | fix(overlay): keep preview controls in sync across settings navigation | Seven clean picks from a70c1d010 through c05ba9060. Shared source identical. No build or tests run. |
| 2026-12-26 | `release/microsoft-store` | `81dbfb65f` | chore(bindings): refresh TTS file job and restart types | `ae8706b6a` | chore(bindings): refresh TTS file job and restart types | Clean pick. Bindings identical. No build or tests run. |
| 2026-12-26 | `release/microsoft-store` | `238c76bda` | chore: bump version to 1.0.68 | `315f7ce1b` | chore: bump version to 1.0.68 | Everything since 1.0.67, history cleaned up in both branches before push. Main-only docs excluded. Source identical to main. Store cargo check, Rust, frontend and TypeScript checks passed. |
| 2026-12-24 | `release/microsoft-store` | `4c32f3c7c` | chore: bump version to 1.0.67 | `9abc6e966` | chore: bump version to 1.0.67 | Main-only release notes excluded. Source identical to main. No Store-side build/tests. |
| 2026-12-24 | `release/microsoft-store` | `4b2a25a08` | fix(windows): pull in tao TaskbarCreated deadlock fix and tauri-build 2.7 | `ff65b0ebf` | fix(windows): pull in tao TaskbarCreated deadlock fix and tauri-build 2.7 | `Cargo.lock` resolved in Store to the same version changes as main. No Store-side build/tests. |
| 2026-12-24 | `release/microsoft-store` | `043db4f5a` | feat(stt): optionally send audio to GPT Astra while recording | `1f08bd301` | feat(stt): optionally send audio to GPT Astra while recording | `code-notes.md` excluded. Source identical to main. TypeScript passed; 540/542 frontend tests (known GigaAM catalog failure; `bindings.ts` lacks the new command until a dev run). No Store-side Rust build. |
| 2026-12-24 | `release/microsoft-store` | `e884cdfdb` | fix(ui): wait for the answer before deleting or replacing data | `dcbaef0ae` | fix(ui): wait for the answer before deleting or replacing data | Clean pick. Source identical to main. TypeScript passed; no Store-side build/tests. `4b2a25a08` (tao deadlock fix) not propagated yet. |
| 2026-12-23 | `release/microsoft-store` | `f61b5d4b2` | feat(keys): let a deleted API key leave its features without a key | `e0166c8c0` | feat(keys): let a deleted API key leave its features without a key | Clean pick. Source identical to main. TypeScript passed; 541/542 frontend tests (known GigaAM catalog failure). |
| 2026-12-22 | `release/microsoft-store` | `53b4fe3c8` | feat(keys): use one list of API keys for the whole app | `cbd02361f` | feat(keys): use one list of API keys for the whole app | Conflicts only in main-only docs (release notes, code notes), kept as in Store. Source identical to main. TypeScript passed; 541/542 frontend tests (known GigaAM catalog failure). |

Entry template:

`| YYYY-MM-DD | target-branch | 'main_sha' | main message | 'branch_sha' | branch message | short issue note |`
