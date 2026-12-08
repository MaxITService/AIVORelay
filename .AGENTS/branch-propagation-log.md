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
| 2026-12-08 | `release/microsoft-store` | `5363d56ba` | chore(bindings): regenerate for DPDFNet-4, Whisper chunking and plaintext key commands | `37a8ab616` | chore(bindings): regenerate for DPDFNet-4, Whisper chunking and plaintext key commands | 25 ordered picks d3dfd8561..5363d56ba (incl. regenerated bindings, identical) incl. DPDFNet-4, mic stall recovery, Whisper chunking, plaintext keys (hidden on Store); docs f17bde0f4/86fe855e6/d9c9e6844 excluded; 1a2bcf8da kept (i18n only). Clean picks; source identical to main. DPDFNet lock hunk (root deps ort, tempfile) kept. No Store-side build/tests. |
| 2026-12-02 | `release/microsoft-store` | `8c709bb74` | chore: bump version to 1.0.59 | `78917a085` | chore: bump version to 1.0.59 | 4 ordered picks f509d2a9e..9672deaf7 + bump; 5c50c9591 already present. Clean picks; source identical to main. No Store-side build/tests. |
| 2026-11-30 | `release/microsoft-store` | `df7b13d15` | chore: bump version to 1.0.58 | `071f36e24` | chore: bump version to 1.0.58 | 22 ordered picks 70e309f52..f43aa7495 + bump; docs 34dff6bb0 excluded. Clean picks; source identical to main. transcribe-cpp 0.5.0 lock hunk applied cleanly; both lockfiles pass `cargo metadata --locked`. No Store-side build/tests. |
| 2026-11-25 | `release/microsoft-store` | `a177a84cb` | feat(benchmark): make reference text easy to find and set from results | `8f59911d5` | feat(benchmark): make reference text easy to find and set from results | Ten ordered picks. TESTING and README changes excluded. Shared source matched after updating What's New for 1.0.57. |
| 2026-11-24 | `release/microsoft-store` | `931baa9c5` | chore(bindings): remove the retired macOS permission reset command | `7599805cf` | chore(bindings): remove the retired macOS permission reset command | Independently generated bindings matched byte for byte. Both branches passed 433 frontend tests and TypeScript. |
| 2026-11-24 | `release/microsoft-store` | `4c76b3dd4` | fix(macos): request onboarding permissions without resetting them | `4066f1ea6` | fix(macos): request onboarding permissions without resetting them | Four ordered picks. Both branches passed 1,439 Rust tests (28 ignored), 433 frontend tests, TypeScript and release translation checks. macOS prompts unverified. |
| 2026-11-23 | `release/microsoft-store` | `d5f756277` | test(stt): add paid Reson8 Rumble-2 checks for live, interim, replay, recording and file | `fae3057ae` | test(stt): add paid Reson8 Rumble-2 checks for live, interim, replay, recording and file | 24 ordered picks c5a4ce9fa..d5f756277 -> 669474ff6..fae3057ae; source identical to main except Store What's New; docs f2962637e/1ba238653 and TESTING/CLI-TTS/code-notes hunks excluded; main tests passed, no Store-side build/tests |
| 2026-11-18 | `release/microsoft-store` | `c54d505ae` | feat(onboarding): guide remote setup toward more providers and allow going back | `e6b115a1b` | feat(onboarding): guide remote setup toward more providers and allow going back | Clean pick; changed onboarding files identical to main; main TypeScript passed, no Store-side build/tests |
| 2026-11-18 | `release/microsoft-store` | `fb5e35401` | feat(autostart): disable administrator autostart in Microsoft Store installs and move it to a developer settings block | `904887d99` | feat(autostart): disable administrator autostart in Microsoft Store installs and move it to a developer settings block | Clean pick; source and bindings identical to main; main-only dev launcher fix e82c95e05 excluded (script absent on Store); main cargo check and TypeScript passed, no Store-side build/tests |
| 2026-11-18 | `release/microsoft-store` | `c696e53ea` | fix(autostart): make administrator autostart reliable and repairable | `4b736f86c` | fix(autostart): make administrator autostart reliable and repairable | Clean pick; source identical to main; bindings.ts not regenerated on either branch (new commands called via invoke); main cargo check and a temporary probe test passed, no Store-side build/tests |

Entry template:

`| YYYY-MM-DD | target-branch | 'main_sha' | main message | 'branch_sha' | branch message | short issue note |`
