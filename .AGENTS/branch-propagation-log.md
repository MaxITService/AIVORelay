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
| 2026-12-30 | `release/microsoft-store` | `d60f690b2` | chore: bump version to 1.0.69 | `0a36feba9` | chore: bump version to 1.0.69 | Everything since 92a4d167b. Main-only docs, .github and scripts/gigaam excluded; Cargo.lock resolved in Store. Shared sources match. Store cargo check, lint and TypeScript passed; 625/626 frontend tests (`bindings.ts` lacks two new commands until a dev run). |
| 2026-12-30 | `release/microsoft-store` | `92a4d167b` | test(benchmark): cover durations shown with the selected language's seconds unit | `55241588a` | test(benchmark): cover durations shown with the selected language's seconds unit | 31 clean picks c537f37e5 to 92a4d167b. Main-only docs and optional scripts/gigaam patch (8f75aa50c, a0c65f7ee, 72ba13a7e) excluded. Shared sources match. Store lint, TypeScript, 619 frontend and 2102 Rust library tests passed. |
| 2026-12-26 | `release/microsoft-store` | `86980a6b2` | docs(help): refresh memory and recording highlights for 1.0.68 | `a3453fc6a` | docs(help): refresh memory and recording highlights for 1.0.68 | Recording indicator 615feb25f to b63fc2e17. Main-only release notes 0cde4d988 excluded. Shared sources match. No local build or tests. |
| 2026-12-26 | `release/microsoft-store` | `308cd4b9e` | feat(settings): explain memory savings and WebView tradeoffs inline | `1cdeb8de8` | feat(settings): explain memory savings and WebView tradeoffs inline | Codex 1ee0f493b to b3fbfbc81. Main-only dev runner e13d30845 excluded. Shared sources match. No Store build or tests. |
| 2026-12-26 | `release/microsoft-store` | `c05ba9060` | fix(overlay): keep preview controls in sync across settings navigation | `87f6ccbaa` | fix(overlay): keep preview controls in sync across settings navigation | Seven clean picks from a70c1d010 through c05ba9060. Shared source identical. No build or tests run. |
| 2026-12-26 | `release/microsoft-store` | `81dbfb65f` | chore(bindings): refresh TTS file job and restart types | `ae8706b6a` | chore(bindings): refresh TTS file job and restart types | Clean pick. Bindings identical. No build or tests run. |
| 2026-12-26 | `release/microsoft-store` | `238c76bda` | chore: bump version to 1.0.68 | `315f7ce1b` | chore: bump version to 1.0.68 | Everything since 1.0.67, history cleaned up in both branches before push. Main-only docs excluded. Source identical to main. Store cargo check, Rust, frontend and TypeScript checks passed. |
| 2026-12-24 | `release/microsoft-store` | `4c32f3c7c` | chore: bump version to 1.0.67 | `9abc6e966` | chore: bump version to 1.0.67 | Main-only release notes excluded. Source identical to main. No Store-side build/tests. |
| 2026-12-24 | `release/microsoft-store` | `4b2a25a08` | fix(windows): pull in tao TaskbarCreated deadlock fix and tauri-build 2.7 | `ff65b0ebf` | fix(windows): pull in tao TaskbarCreated deadlock fix and tauri-build 2.7 | `Cargo.lock` resolved in Store to the same version changes as main. No Store-side build/tests. |
| 2026-12-24 | `release/microsoft-store` | `043db4f5a` | feat(stt): optionally send audio to GPT Astra while recording | `1f08bd301` | feat(stt): optionally send audio to GPT Astra while recording | `code-notes.md` excluded. Source identical to main. TypeScript passed; 540/542 frontend tests (known GigaAM catalog failure; `bindings.ts` lacks the new command until a dev run). No Store-side Rust build. |

Entry template:

`| YYYY-MM-DD | target-branch | 'main_sha' | main message | 'branch_sha' | branch message | short issue note |`
