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
| 2026-12-24 | `release/microsoft-store` | `4b2a25a08` | fix(windows): pull in tao TaskbarCreated deadlock fix and tauri-build 2.7 | `ff65b0ebf` | fix(windows): pull in tao TaskbarCreated deadlock fix and tauri-build 2.7 | `Cargo.lock` resolved in Store to the same version changes as main. No Store-side build/tests. |
| 2026-12-24 | `release/microsoft-store` | `043db4f5a` | feat(stt): optionally send audio to GPT Astra while recording | `1f08bd301` | feat(stt): optionally send audio to GPT Astra while recording | `code-notes.md` excluded. Source identical to main. TypeScript passed; 540/542 frontend tests (known GigaAM catalog failure; `bindings.ts` lacks the new command until a dev run). No Store-side Rust build. |
| 2026-12-24 | `release/microsoft-store` | `e884cdfdb` | fix(ui): wait for the answer before deleting or replacing data | `dcbaef0ae` | fix(ui): wait for the answer before deleting or replacing data | Clean pick. Source identical to main. TypeScript passed; no Store-side build/tests. `4b2a25a08` (tao deadlock fix) not propagated yet. |
| 2026-12-23 | `release/microsoft-store` | `f61b5d4b2` | feat(keys): let a deleted API key leave its features without a key | `e0166c8c0` | feat(keys): let a deleted API key leave its features without a key | Clean pick. Source identical to main. TypeScript passed; 541/542 frontend tests (known GigaAM catalog failure). |
| 2026-12-22 | `release/microsoft-store` | `53b4fe3c8` | feat(keys): use one list of API keys for the whole app | `cbd02361f` | feat(keys): use one list of API keys for the whole app | Conflicts only in main-only docs (release notes, code notes), kept as in Store. Source identical to main. TypeScript passed; 541/542 frontend tests (known GigaAM catalog failure). |
| 2026-12-22 | `release/microsoft-store` | `bb3d280d9` | fix(ui): shorten model descriptions in the footer model menu | `a75efe9e7` | fix(ui): shorten model descriptions in the footer model menu | Clean pick. Source identical to main. TypeScript passed; 541/542 frontend tests (known GigaAM catalog failure). |
| 2026-12-22 | `release/microsoft-store` | `2673bf792` | chore: bump version to 1.0.66 | `3f83f2506` | chore: bump version to 1.0.66 | Clean pick. Source identical to main. No Store-side build/tests. |
| 2026-12-22 | `release/microsoft-store` | `cb944f572` | fix(ui): add an API key from one row, then choose its provider | `f18336128` | fix(ui): add an API key from one row, then choose its provider | Clean pick. Source identical to main. No Store-side build/tests. |
| 2026-12-22 | `release/microsoft-store` | `436f4d2ea` | fix(ui): name settings by what they do | `ab9acf8c2` | fix(ui): name settings by what they do | `docs/help-sections.md` excluded (Store has its own text). Source identical to main. No Store-side build/tests. |
| 2026-12-22 | `release/microsoft-store` | `79fc954aa` | feat(stt): use several named API keys per provider as fallback routes | `2165f9305` | feat(stt): use several named API keys per provider as fallback routes | `code-notes.md` excluded. Source identical to main. No Store-side build/tests. |

Entry template:

`| YYYY-MM-DD | target-branch | 'main_sha' | main message | 'branch_sha' | branch message | short issue note |`
