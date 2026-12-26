# Branching Status
Branch tags: #branch/main #branch/release-microsoft-store

Operational note: this file is a quick reference, not the sole source of truth for the next propagation start point.
Before starting a new `main` -> branch sync, verify the target branch directly with git history (`git log`, `git cherry`, and if needed `git reflog`).

## release/microsoft-store

Last synced commit from `main` is `308cd4b9e` — feat(settings): explain memory savings and WebView tradeoffs inline.

Current alignment (2026-12-26): main 308cd4b9e maps to Store 1cdeb8de8 (Codex lifecycle and memory settings). Main-only dev launcher e13d30845 excluded. Shared sources match. No Store build or tests.
Current alignment (2026-12-26): main c05ba9060 maps to Store 87f6ccbaa (overlay preview controls, bindings, translations and experimental warning spacing). Shared sources match. No build or tests run.
Current alignment (2026-12-26): main 81dbfb65f maps to Store ae8706b6a (generated TTS bindings). Bindings match. No build or tests run.
Current alignment (2026-12-26): main 238c76bda maps to Store 315f7ce1b (everything since 1.0.67, version 1.0.68 and its What's New). Shared sources match. Store cargo check, Rust, frontend and TypeScript checks passed.
Current alignment (2026-12-24): main 4c32f3c7c maps to Store 9abc6e966 (version 1.0.67 and its What's New). Shared sources match. No Store-side build.
Current alignment (2026-12-24): main 4b2a25a08 maps to Store ff65b0ebf (tao TaskbarCreated deadlock fix, tauri-build 2.7). Cargo.lock resolved in Store; no Store-side build.
Current alignment (2026-12-24): main 043db4f5a maps to Store 1f08bd301 (audio sent to GPT Astra while recording). Shared sources match. TypeScript passed; no Store-side build.
Current alignment (2026-12-24): main e884cdfdb maps to Store dcbaef0ae (confirmation prompts wait for the answer). Shared sources match. TypeScript passed; no Store-side build.
Current alignment (2026-12-22): main f61b5d4b2 maps to Store e0166c8c0 (API key deletion without fallback). Shared sources match. TypeScript passed; no Store-side build.
Current alignment (2026-12-22): main 53b4fe3c8 maps to Store cbd02361f (one app-wide list of API keys). Shared sources match. TypeScript passed; no Store-side build.
Current alignment (2026-12-22): main bb3d280d9 maps to Store a75efe9e7 (short model descriptions in the footer menu). Shared sources match. TypeScript passed; no Store-side build.
Current alignment (2026-12-22): main 2673bf792 maps to Store 3f83f2506 (version 1.0.66 and its What's New). Shared sources match. No Store-side build or tests.
Current alignment (2026-12-22): main cb944f572 maps to Store f18336128 (one row to add an API key, provider chosen after). Shared sources match. No Store-side build or tests.
Current alignment (2026-12-22): main 436f4d2ea maps to Store ab9acf8c2 (several API keys per provider, plain-language setting names). Shared sources match. No Store-side build or tests.
Current alignment (2026-12-22): main c56c69d9e maps to Store ec9ef44ac (fallback pause hours inside the sentence). Shared sources match. No Store-side build or tests.
Current alignment (2026-12-22): main efedb9eab maps to Store fd6ad871c (plain-language fallback pauses). Shared sources match. No Store-side build or tests.
Current alignment (2026-12-22): main d0ebac534 maps to Store b8e87ce78 (recordings compressed while they are made). Shared sources match. No Store-side build or tests.
Current alignment (2026-12-22): main 2b9354955 maps to Store 2f3308287 (Ogg Opus compression for the audio LLMs). Shared sources match. No Store-side build or tests.
Current alignment (2026-12-22): main 258bf7c75 maps to Store 81db1085c (AivoRelay named in the built-in audio LLM prompt). Shared sources match. No Store-side build or tests.
Current alignment (2026-12-22): main 8e241c712 maps to Store 391a2a51a (separate system prompts for Astra, Neon and Helium). Shared sources match. No Store-side build.
Current alignment (2026-12-22): main 98107b184 maps to Store 1306f7da6 (model and thinking-level recommendations, UI label fixes). Shared sources match. No Store-side build.
Current alignment (2026-12-22): main 881279380 maps to Store 334bebc63 (Vertex AI and Vercel routes for Gemini Neon/Helium). Shared sources match. No Store-side build or tests.
Current alignment (2026-12-22): main 5b2b36213 maps to Store 7dac2c711 (Antigravity setup card, quota phrase check). Shared sources match. No Store-side build or tests.
Current alignment (2026-12-22): main 98846d397 maps to Store 5fa479e1d (Antigravity route, prompt variables, new audio LLM prompt). Shared sources match. No Store-side build or tests.
Current alignment (2026-12-22): main 906e87078 maps to Store bcb4375c6 (Gemini Neon/Helium STT). Shared sources match. No Store-side build or tests.
Current alignment (2026-12-22): main b56669b3a maps to Store a4d269b57. Shared sources match. Store packaging retained. Release builds pending.
Current alignment (2026-12-20): main 556441ac1 maps to Store 4ece21850. Shared sources match. Store packaging retained. Release builds pending.

Current alignment (2026-12-18): main 48cfd3cd2 maps to Store b44b53647. Shared application sources match. Store packaging retained. Release builds pending.
Current alignment (2026-12-16): main d9464a932 (chore: bump version to 1.0.62) maps to Store f181e8e80. Picks: Astra 19.5-minute limit and Codex-to-API fallback (b208e917b), CLI-SPEECH-TO-TEXT.md brought to main state (f2de8a5b0), 1.0.62 bump (release-notes/main.md excluded). Application source identical to main. No Store-side build or tests.
Current alignment (2026-12-02): main 8c709bb74 (chore: bump version to 1.0.59) maps to Store 78917a085. 4 runtime commits f509d2a9e..9672deaf7 picked cleanly in order (OpenAI tts-1 default voice, Benchmark Gemini mode/boost display, Gemini Live repeated-text fix); 5c50c9591 was already present. Application source identical to main. No Store-side build or tests.

Current alignment (2026-11-25) covers the ten source commits `51caafea9` through `a177a84cb`, ending at Store `8f59911d5`. The picks include Benchmark, ElevenLabs, TTS, Deepgram, CLI, and Linux tray fixes. The Store copy of TESTING and README and the branch-specific package configuration were preserved. Shared source and bindings match after the 1.0.57 What's New update. Both Windows lockfiles were resolved independently with only the app version changed.

Current alignment (2026-11-24) covers `bbcad443c` → `3c81a6f12` (Benchmark recording and Cancel), `f3ec572b1` → `93f99433b` (Soniox upload cleanup), `373317e1d` → `403e620b6` (Benchmark Cancel isolation), and `4c76b3dd4` → `4066f1ea6` (macOS permissions). Each branch passed 1,439 Rust library tests (28 ignored), 433 frontend tests, TypeScript and release translation checks. The existing Store What's New differences remain. macOS compilation and prompts are unverified.

The bindings follow-up `931baa9c5` → `7599805cf` removed the retired command from the generated TypeScript on both branches. Separate exports matched byte for byte. Each branch then passed 433 frontend tests and TypeScript.

Current alignment (2026-11-23): main d5f756277 (test(stt): add paid Reson8 Rumble-2 checks for live, interim, replay, recording and file) maps to Store fae3057ae. 24 runtime/UI/test commits after the 1.0.56 bump (c5a4ce9fa..d5f756277) picked in order -> 669474ff6..fae3057ae; application source and bindings identical to main except the existing Store What's New. Excluded docs: f2962637e, 1ba238653 and the TESTING.md, CLI-TEXT-TO-SPEECH.md and code-notes hunks of 7b31d94b0, 158589cfb and bc4eac973. Main Rust 1439 passed / 27 ignored, frontend 433 passed, paid Reson8 5/5; no Store-side build or tests.
Current alignment (2026-11-18): main c54d505ae (feat(onboarding): guide remote setup toward more providers and allow going back) maps to Store e6b115a1b. Clean pick; changed onboarding files identical to main. Main TypeScript passed; no Store-side build or tests.
Current alignment (2026-11-18): main fb5e35401 (feat(autostart): disable administrator autostart in Microsoft Store installs and move it to a developer settings block) maps to Store 904887d99. Clean pick; application source and bindings identical to main. Main-only dev launcher fix e82c95e05 excluded. Main cargo check and TypeScript passed; no Store-side build or tests.
Current alignment (2026-11-18): main c696e53ea (fix(autostart): make administrator autostart reliable and repairable) maps to Store 4b736f86c. Clean pick on top of the 1.0.55 alignment below; application source identical to main. Main cargo check and a temporary probe test passed; no Store-side build or tests.
Current alignment (2026-11-17): main 9076a0641 (chore: bump version to 1.0.55) maps to Store 986c46259 (chore: bump version to 1.0.55). Six runtime/UI commits (bindings refresh, TTS hotkey-release fix, Administrator title/tray and hide option, ElevenLabs Scribe options) were picked cleanly; application source and committed bindings are identical to main. Docs, README and main-only workflow change dbb444cb excluded. Store lockfile changed only the app version. User-confirmed main build passed; no Store-side build or tests were run.
Current alignment (2026-11-15): main 213eb619b (chore: bump version to 1.0.54) maps to Store 437270f6e (chore: bump version to 1.0.54). Application source and committed bindings are identical. Store merge 4e7d5d23b includes main 5569623a2 (refactor(distribution): share edition-aware runtime across desktop and Store); branch-local app-edition embeds standard/store policy. Store MSI/ZIP/MSIX keep self-update and adjacent portable storage disabled. Build/AVX2, signing, dependencies, workflows and docs remain branch-local. Independent Cargo.lock resolution changed only the app version. Main Rust 1371 passed / 27 ignored; both frontend suites 418 passed and TypeScript clean. Store Rust 1371 passed / 27 ignored after one transient cache file-lock retry.
Maintenance rule: after a successful `main` -> `release/microsoft-store` propagation, update this main-copy cursor and the `release/microsoft-store` worktree copy together.
Note: the cursor covers the reviewed source state reflected in Store content, including documented intentional exclusions; docs-only cursor updates do not advance it and excluded commits are not pending work.
Current alignment (2026-11-14): main 9c1890a14 (chore: bump version to 1.0.53) maps to Store 0580763b0; generated bindings were approved and adapted to each branch. 38 ordered code/version adaptations preserve Store updater, AVX2, unsigned packaging, and documentation boundaries. Store-only 1ae839779 aligns existing filler-word capitalization tests with main. Linux helper fix 5975e19e6 maps to 726b162f9. Main-only shared build workflow 838341c80 pins Rust 1.99.1 because ort-sys rc.12 assumes the pre-1.100 Cargo output layout; Store is built by this workflow. Main/Store frontend suites passed (409/303) and TypeScript checks passed; Store library run had 1150 passes and two stale test failures, followed by 42/42 text tests after alignment. The first package run exposed the toolchain mismatch and Linux helper error; corrected CI verification is pending.
Latest Soniox change (2026-11-03): main 445b1e2c/a8345893/a3846298 map to Store 7e3b2a70/f4bc432d/749dcdc7. Soniox defaults moved to v6; v5 users get a startup update toast. Frontend typecheck/translations passed; no cargo build.
Latest UI change (2026-11-03): main 72b72d57 maps to Store f09fd445. LLM model refresh buttons highlight unfetched server lists and provide localized fetching/search hints. Static review only; the current user dev console is unavailable, no separate build/tests started.
Latest runtime fix (2026-11-03): main 28fc0b92 maps to Store 4763ad08. Active warning indicators now expire after 30 seconds; dismissing an error clears its linked notice and tray warning. Static review only for this fix: the user dev console is unavailable, and no separate build/tests were started.
Current alignment (2026-11-03): source consolidation, numeric version 1.0.52, approved English/Russian What's New and regenerated branch-specific bindings are committed. Main bdfee1b8 maps to Store c14e108f; main 1b3077b6 maps to Store cf4dc08d. Startup duplicate-shortcut migration 676192c6 maps to Store 387362f6 before the respective version bumps; only failed bindings conflicting with registered actions are cleared, with retained localized startup toasts. Both Windows x64 debug Tauri builds (including TypeScript and Vite) passed on Rust 1.99.1 after debug startup regenerated bindings. No tests, installers, signing, tags or pushes were run. Main-only README and release notes remain excluded; Store AVX2, updater 2.10.0 and packaging boundaries are preserved.
Alignment note: On 2026-10-26, 68 code/build commits through 1.0.51 bump c59c4173 -> 443efedd were propagated; docs, Nix, updater and main-only CI were excluded, and the Store release workflows were removed because main's release.yml now builds this branch into the shared `vX.Y.Z` draft. Earlier: on 2026-10-16, 32 runtime/UI commits after 1.0.49 were propagated through 62c7d98a — Update the local speech engine to transcribe-cpp 0.4.0 — mapping to 58081012. Main release preparation 24c0841c — chore: bump version to 1.0.50 — maps to Store ba18a2f8, followed only by the bindings fix 8043e997 -> b22f9618 and build fix e5d52377 -> 24e3d8c6, with matching numeric versions and English/Russian What's New since 1.0.49. Main-only README, sync, code, TESTING and build-environment notes were excluded. Pitch tests and Gemini final-word grace were adapted around existing Store exclusions; network tests remain excluded. The emergency updater exclusion and Store packaging, signing, AVX2 and dependency differences remain intact. The Store lockfile was regenerated locally; only the app version and transcribe-cpp changed.
Sync rule: for this branch, source commits come from `main` only.
Propagation scope rule: keep application source shared with main; preserve the Store edition marker and build/package/AVX2 configuration. Review updater changes against the shared edition lock; AVX512-only distribution changes remain excluded.

## integration/cuda (frozen)

Frozen branch head: `ac2ee48a` — docs(sync): record 1.0.22 CUDA propagation.
Keep its existing build documentation and release infrastructure intact, but do not propagate `main` updates into this branch unless the user explicitly unfreezes it.

## integration/combined (frozen)

Frozen branch head: `10d35c4f` — docs(sync): record 1.0.22 combined propagation.
Keep its existing build documentation and release infrastructure intact, but do not propagate `main` updates into this branch unless the user explicitly unfreezes it.
