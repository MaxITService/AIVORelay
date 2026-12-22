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
| 2026-12-22 | `release/microsoft-store` | `436f4d2ea` | fix(ui): name settings by what they do | `ab9acf8c2` | fix(ui): name settings by what they do | `docs/help-sections.md` excluded (Store has its own text). Source identical to main. No Store-side build/tests. |
| 2026-12-22 | `release/microsoft-store` | `79fc954aa` | feat(stt): use several named API keys per provider as fallback routes | `2165f9305` | feat(stt): use several named API keys per provider as fallback routes | `code-notes.md` excluded. Source identical to main. No Store-side build/tests. |
| 2026-12-22 | `release/microsoft-store` | `2832d2191` | fix(ui): say what cloud speech settings do in plain words | `34a20cdd6` | fix(ui): say what cloud speech settings do in plain words | Clean pick. Source identical to main. No Store-side build/tests. |
| 2026-12-22 | `release/microsoft-store` | `c56c69d9e` | fix(ui): put the fallback pause hours inside the sentence | `ec9ef44ac` | fix(ui): put the fallback pause hours inside the sentence | Clean pick. Source identical to main. No Store-side build/tests. |
| 2026-12-22 | `release/microsoft-store` | `efedb9eab` | fix(ui): explain fallback pauses in plain words | `fd6ad871c` | fix(ui): explain fallback pauses in plain words | Clean picks, with 8f77b4dbc -> 71c18a7b5 (profile payload type fix). Source identical to main. No Store-side build/tests. |
| 2026-12-22 | `release/microsoft-store` | `d0ebac534` | feat(stt): compress recordings while they are made | `b8e87ce78` | feat(stt): compress recordings while they are made | Code-notes hunk excluded. Source identical to main. Main passed 1801 Rust library tests; no Store-side build/tests. |
| 2026-12-22 | `release/microsoft-store` | `2b9354955` | feat(stt): compress recordings sent to the audio LLMs, with a level choice | `2f3308287` | feat(stt): compress recordings sent to the audio LLMs, with a level choice | Code-notes hunk excluded. Source identical to main. Main passed 1796 Rust library tests; no Store-side build/tests. |
| 2026-12-22 | `release/microsoft-store` | `258bf7c75` | fix(stt): name AivoRelay at the start of the built-in audio LLM prompt | `81db1085c` | fix(stt): name AivoRelay at the start of the built-in audio LLM prompt | Clean pick. Source identical to main. No Store-side build/tests. |
| 2026-12-22 | `release/microsoft-store` | `8e241c712` | feat(stt): give Astra, Neon and Helium their own system prompts | `391a2a51a` | feat(stt): give Astra, Neon and Helium their own system prompts | Clean pick. Source identical to main. TypeScript passed; 541/542 frontend tests, catalogGigaam still fails on the outdated Store node_modules. |
| 2026-12-22 | `release/microsoft-store` | `98107b184` | feat(ui): recommend models and thinking level, note the shared LLM STT prompt | `1306f7da6` | feat(ui): recommend models and thinking level, note the shared LLM STT prompt | Clean picks, with 8a6ea689e -> f754aebad (UI label fixes). Source identical to main. TypeScript passed; 539/540 frontend tests, catalogGigaam fails on the Store catalog (not touched here). |

Entry template:

`| YYYY-MM-DD | target-branch | 'main_sha' | main message | 'branch_sha' | branch message | short issue note |`
