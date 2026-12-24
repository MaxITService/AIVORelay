//! Media-key shortcut parsing, cross-engine normalization, pulse/latch state
//! machine, and Windows low-level hook handling.
//!
//! On Windows, Bluetooth AVRCP headset buttons (e.g. AirPods stem tap) inject
//! `VK_MEDIA_PLAY_PAUSE` (`0xB3`, `scanCode = 0`, `flags = LLKHF_INJECTED`)
//! with KEY DOWN ONLY and never send a KEY UP. Standard shortcut engines
//! (`handy-keys::HotkeyManager`, `rdev`, `global-hotkey`) latch the hotkey on
//! the first press and ignore every subsequent tap until a key-up arrives.
//!
//! Physical keyboards, by contrast, send a non-zero scancode with
//! `LLKHF_EXTENDED`, auto-repeat every ~30 ms after ~500 ms when held, and
//! emit a real key-up on release.

use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Synthetic release delay for down-only injected media buttons (such as
/// Bluetooth headset Play/Pause). Short enough to stay below the minimum
/// hold-or-toggle threshold (50 ms) and feel instant on rapid start/stop taps,
/// while absorbing driver/switch bounce within the window.
pub const DOWN_ONLY_PULSE_RELEASE_DELAY: Duration = Duration::from_millis(40);

/// Safety-net unlatch delay for non-injected media keys whose key-up never
/// arrives. Auto-repeat stops for good when another key is pressed, so silence
/// alone does not mean the key was released; the delay is long on purpose.
pub const PHYSICAL_STUCK_MEDIA_RELEASE_DELAY: Duration = Duration::from_secs(300);

/// A key-down this long after the previous one is a new press, not a repeat:
/// Windows' slowest keyboard repeat delay is 1000 ms.
pub const PHYSICAL_MEDIA_REPEAT_GAP: Duration = Duration::from_millis(1500);

/// Windows virtual-key codes for the four standard transport media keys.
pub const VK_MEDIA_NEXT_TRACK: u16 = 0xB0;
pub const VK_MEDIA_PREV_TRACK: u16 = 0xB1;
pub const VK_MEDIA_STOP: u16 = 0xB2;
pub const VK_MEDIA_PLAY_PAUSE: u16 = 0xB3;

const LLKHF_INJECTED_FLAG: u32 = 0x10;

/// Transport media keys that can be emitted as down-only pulses by Bluetooth
/// headsets and media remotes on Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MediaKey {
    PlayPause,
    Stop,
    PrevTrack,
    NextTrack,
}

impl MediaKey {
    /// Parse a single key token (case-insensitive) from any shortcut engine or
    /// browser event spelling.
    pub fn from_token(token: &str) -> Option<Self> {
        let compact: String = token
            .chars()
            .filter(|ch| !ch.is_whitespace() && *ch != '_' && *ch != '-')
            .collect::<String>()
            .to_ascii_lowercase();

        match compact.as_str() {
            "playpause" | "mediaplaypause" => Some(Self::PlayPause),
            "stop" | "mediastop" => Some(Self::Stop),
            "prevtrack" | "mediatrackprevious" | "mediatrackprev" => Some(Self::PrevTrack),
            "nexttrack" | "mediatracknext" => Some(Self::NextTrack),
            _ => None,
        }
    }

    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub fn from_windows_vk(vk: u16) -> Option<Self> {
        match vk {
            VK_MEDIA_PLAY_PAUSE => Some(Self::PlayPause),
            VK_MEDIA_STOP => Some(Self::Stop),
            VK_MEDIA_PREV_TRACK => Some(Self::PrevTrack),
            VK_MEDIA_NEXT_TRACK => Some(Self::NextTrack),
            _ => None,
        }
    }

    /// Key spelling expected by `handy-keys`.
    pub fn handy_keys_token(self) -> &'static str {
        match self {
            Self::PlayPause => "playpause",
            Self::Stop => "stop",
            Self::PrevTrack => "prevtrack",
            Self::NextTrack => "nexttrack",
        }
    }

    /// Key spelling expected by `tauri-plugin-global-shortcut` / `global-hotkey`.
    pub fn tauri_token(self) -> &'static str {
        match self {
            Self::PlayPause => "mediaplaypause",
            Self::Stop => "mediastop",
            Self::PrevTrack => "mediatrackprevious",
            Self::NextTrack => "mediatracknext",
        }
    }

    /// Canonical key identity used for cross-engine conflict detection.
    pub fn canonical_shape_token(self) -> &'static str {
        self.tauri_token()
    }
}

/// Normalize a single key token into the spelling `handy-keys` expects, if it
/// represents a media key.
pub fn normalize_media_token_for_handy_keys(token: &str) -> Option<&'static str> {
    MediaKey::from_token(token).map(MediaKey::handy_keys_token)
}

/// Normalize a shortcut string so any media-key token uses the spelling
/// accepted by `tauri-plugin-global-shortcut` (`global-hotkey`).
pub fn normalize_shortcut_for_tauri(raw: &str) -> String {
    raw.split('+')
        .map(|part| {
            let trimmed = part.trim();
            if let Some(media_key) = MediaKey::from_token(trimmed) {
                media_key.tauri_token().to_string()
            } else {
                trimmed.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// Returns `true` when a Windows `WH_KEYBOARD_LL` media-key event matches the
/// down-only injected signature emitted by Bluetooth headsets (`scanCode == 0`
/// or `LLKHF_INJECTED`).
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn is_windows_down_only_media_event(scan_code: u32, flags: u32) -> bool {
    scan_code == 0 || (flags & LLKHF_INJECTED_FLAG) != 0
}

/// Side-aware modifier bitmask with matching semantics identical to `handy-keys`.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct ModifierMask(pub u8);

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
impl ModifierMask {
    pub const EMPTY: Self = Self(0);
    pub const CTRL_LEFT: Self = Self(1 << 0);
    pub const CTRL_RIGHT: Self = Self(1 << 1);
    pub const SHIFT_LEFT: Self = Self(1 << 2);
    pub const SHIFT_RIGHT: Self = Self(1 << 3);
    pub const ALT_LEFT: Self = Self(1 << 4);
    pub const ALT_RIGHT: Self = Self(1 << 5);
    pub const ALT: Self = Self(Self::ALT_LEFT.0 | Self::ALT_RIGHT.0);
    pub const WIN_LEFT: Self = Self(1 << 6);
    pub const WIN_RIGHT: Self = Self(1 << 7);
    pub const WIN: Self = Self(Self::WIN_LEFT.0 | Self::WIN_RIGHT.0);

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn intersects_menu_modifiers(self) -> bool {
        (self.0 & (Self::ALT.0 | Self::WIN.0)) != 0
    }

    /// Check whether `held` (physical side-specific modifiers) satisfies `self`.
    /// A family with both bits set matches either side; side-specific bits
    /// (`CTRL_LEFT`) require that exact side; absent families require neither
    /// side to be held.
    pub fn matches(self, held: Self) -> bool {
        let families = [
            (Self::CTRL_LEFT.0, Self::CTRL_RIGHT.0),
            (Self::SHIFT_LEFT.0, Self::SHIFT_RIGHT.0),
            (Self::ALT_LEFT.0, Self::ALT_RIGHT.0),
            (Self::WIN_LEFT.0, Self::WIN_RIGHT.0),
        ];

        for (left, right) in families {
            let mask = left | right;
            let required = self.0 & mask;
            let current = held.0 & mask;
            let family_matches = if required == 0 {
                current == 0
            } else if required == mask {
                current != 0
            } else {
                current == required
            };
            if !family_matches {
                return false;
            }
        }
        true
    }

    fn parse_token(token: &str) -> Option<Self> {
        let compact: String = token
            .chars()
            .filter(|ch| !ch.is_whitespace() && *ch != '_' && *ch != '-')
            .collect::<String>()
            .to_ascii_lowercase();

        if compact == "altgr" {
            return Some(Self::ALT_RIGHT);
        }

        let (base, side) = if let Some(rest) = compact.strip_suffix("left") {
            (rest, Some('l'))
        } else if let Some(rest) = compact.strip_suffix("right") {
            (rest, Some('r'))
        } else if let Some(rest) = compact.strip_prefix("left") {
            (rest, Some('l'))
        } else if let Some(rest) = compact.strip_prefix("right") {
            (rest, Some('r'))
        } else if compact.starts_with('l') && compact.len() > 1 {
            (&compact[1..], Some('l'))
        } else if compact.starts_with('r') && compact.len() > 1 {
            (&compact[1..], Some('r'))
        } else {
            (compact.as_str(), None)
        };

        let (left, right) = match base {
            "ctrl" | "control" => (Self::CTRL_LEFT, Self::CTRL_RIGHT),
            "shift" => (Self::SHIFT_LEFT, Self::SHIFT_RIGHT),
            "alt" | "opt" | "option" => (Self::ALT_LEFT, Self::ALT_RIGHT),
            "win" | "windows" | "super" | "meta" | "cmd" | "command" => {
                (Self::WIN_LEFT, Self::WIN_RIGHT)
            }
            _ => return None,
        };

        Some(match side {
            Some('l') => left,
            Some('r') => right,
            _ => left.union(right),
        })
    }
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ParsedMediaShortcut {
    pub key: MediaKey,
    pub modifiers: ModifierMask,
}

/// Parse `raw` as a media-key shortcut. Returns `None` if the shortcut is
/// empty, malformed, contains multiple non-modifier keys, or does not use a
/// supported media key.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn parse_media_shortcut(raw: &str) -> Option<ParsedMediaShortcut> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let mut modifiers = ModifierMask::EMPTY;
    let mut media_key: Option<MediaKey> = None;

    for part in trimmed.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        if let Some(m) = ModifierMask::parse_token(part) {
            modifiers = modifiers.union(m);
        } else if let Some(key) = MediaKey::from_token(part) {
            if media_key.is_some() {
                return None;
            }
            media_key = Some(key);
        } else {
            return None;
        }
    }

    media_key.map(|key| ParsedMediaShortcut { key, modifiers })
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn is_media_key_shortcut(raw: &str) -> bool {
    parse_media_shortcut(raw).is_some()
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawMediaKeyEvent {
    pub key: MediaKey,
    pub modifiers: ModifierMask,
    pub is_key_down: bool,
    pub is_down_only: bool,
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaKeyDispatch {
    pub binding_id: String,
    pub hotkey_string: String,
    pub pressed: bool,
    pub is_down_only_pulse: bool,
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[derive(Debug, Clone)]
struct RegisteredMediaBinding {
    hotkey_string: String,
    shortcut: ParsedMediaShortcut,
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[derive(Debug, Clone)]
struct LatchedMediaBinding {
    key: MediaKey,
    hotkey_string: String,
    last_down: Instant,
    release_deadline: Instant,
    is_down_only_pulse: bool,
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
impl LatchedMediaBinding {
    fn into_release(self, binding_id: String) -> MediaKeyDispatch {
        MediaKeyDispatch {
            binding_id,
            hotkey_string: self.hotkey_string,
            pressed: false,
            is_down_only_pulse: self.is_down_only_pulse,
        }
    }
}

/// Pure pulse/latch/repeat-guard state machine for media-key shortcuts.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[derive(Debug, Default)]
pub struct MediaKeyPulseState {
    bindings: HashMap<String, RegisteredMediaBinding>,
    latched: HashMap<String, LatchedMediaBinding>,
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
impl MediaKeyPulseState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(
        &mut self,
        binding_id: String,
        hotkey_string: String,
        shortcut: ParsedMediaShortcut,
    ) -> Result<(), String> {
        if self.bindings.contains_key(&binding_id) {
            return Err(format!(
                "Media-key shortcut '{}' is already registered",
                binding_id
            ));
        }

        if let Some((existing_id, existing)) = self
            .bindings
            .iter()
            .find(|(_, existing)| existing.shortcut == shortcut)
        {
            return Err(format!(
                "Shortcut '{}' is already in use by '{}' ({})",
                hotkey_string, existing_id, existing.hotkey_string
            ));
        }

        self.latched.remove(&binding_id);
        self.bindings.insert(
            binding_id,
            RegisteredMediaBinding {
                hotkey_string,
                shortcut,
            },
        );
        Ok(())
    }

    /// Removes a binding. A binding that is still held returns its release, so
    /// a Push-to-Talk recording does not stay on without a key to end it.
    pub fn unregister(&mut self, binding_id: &str) -> Option<MediaKeyDispatch> {
        self.bindings.remove(binding_id);
        self.latched
            .remove(binding_id)
            .map(|latched| latched.into_release(binding_id.to_string()))
    }

    pub fn shortcuts_snapshot(&self) -> Vec<ParsedMediaShortcut> {
        self.bindings.values().map(|b| b.shortcut).collect()
    }

    pub fn on_event(&mut self, event: RawMediaKeyEvent, now: Instant) -> Vec<MediaKeyDispatch> {
        let mut dispatches = Vec::new();

        if event.is_key_down {
            let release_delay = if event.is_down_only {
                DOWN_ONLY_PULSE_RELEASE_DELAY
            } else {
                PHYSICAL_STUCK_MEDIA_RELEASE_DELAY
            };

            // Repeats and switch bounce belong to the press that latched the key,
            // even if the held modifiers have changed since. They only extend it.
            let mut is_repeat = false;
            let mut lost_key_up = Vec::new();
            for (id, latched) in self.latched.iter_mut().filter(|(_, l)| l.key == event.key) {
                if !latched.is_down_only_pulse
                    && now.saturating_duration_since(latched.last_down) >= PHYSICAL_MEDIA_REPEAT_GAP
                {
                    lost_key_up.push(id.clone());
                } else {
                    latched.last_down = now;
                    latched.release_deadline = now + release_delay;
                    is_repeat = true;
                }
            }
            lost_key_up.sort();
            for id in lost_key_up {
                if let Some(latched) = self.latched.remove(&id) {
                    dispatches.push(latched.into_release(id));
                }
            }
            if is_repeat {
                return dispatches;
            }

            let mut matching_ids: Vec<String> = self
                .bindings
                .iter()
                .filter(|(_, reg)| {
                    reg.shortcut.key == event.key && reg.shortcut.modifiers.matches(event.modifiers)
                })
                .map(|(id, _)| id.clone())
                .collect();
            matching_ids.sort();

            for id in matching_ids {
                let Some(reg) = self.bindings.get(&id) else {
                    continue;
                };
                self.latched.insert(
                    id.clone(),
                    LatchedMediaBinding {
                        key: event.key,
                        hotkey_string: reg.hotkey_string.clone(),
                        last_down: now,
                        release_deadline: now + release_delay,
                        is_down_only_pulse: event.is_down_only,
                    },
                );
                dispatches.push(MediaKeyDispatch {
                    binding_id: id,
                    hotkey_string: reg.hotkey_string.clone(),
                    pressed: true,
                    is_down_only_pulse: event.is_down_only,
                });
            }
        } else {
            // Release any latched binding owned by this media key regardless of
            // whether modifiers were released first.
            let mut to_release: Vec<String> = self
                .latched
                .iter()
                .filter(|(_, latched)| latched.key == event.key)
                .map(|(id, _)| id.clone())
                .collect();
            to_release.sort();

            for id in to_release {
                if let Some(latched) = self.latched.remove(&id) {
                    dispatches.push(latched.into_release(id));
                }
            }
        }

        dispatches
    }

    pub fn next_release_deadline(&self) -> Option<Instant> {
        self.latched
            .values()
            .map(|latched| latched.release_deadline)
            .min()
    }

    pub fn poll_expired(&mut self, now: Instant) -> Vec<MediaKeyDispatch> {
        let mut expired_ids: Vec<String> = self
            .latched
            .iter()
            .filter(|(_, latched)| latched.release_deadline <= now)
            .map(|(id, _)| id.clone())
            .collect();
        expired_ids.sort();

        let mut dispatches = Vec::new();
        for id in expired_ids {
            if let Some(latched) = self.latched.remove(&id) {
                dispatches.push(latched.into_release(id));
            }
        }
        dispatches
    }
}

#[cfg(target_os = "windows")]
mod windows_backend {
    use super::*;
    use log::{debug, error, info, warn};
    use std::cell::{Cell, RefCell};
    use std::collections::HashSet;
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use tauri::{AppHandle, Manager};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
        KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_RCONTROL,
        VK_RMENU, VK_RSHIFT, VK_RWIN,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        MsgWaitForMultipleObjects, PeekMessageW, RegisterClassW, SetWindowsHookExW,
        TranslateMessage, UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT, MSG, PM_REMOVE,
        QS_ALLINPUT, WH_KEYBOARD_LL, WINDOW_EX_STYLE, WINDOW_STYLE, WM_KEYDOWN, WM_KEYUP,
        WM_POWERBROADCAST, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP, WNDCLASSW,
    };

    use crate::settings::ShortcutBinding;

    const HOOK_LOOP_TIMEOUT_MS: u32 = 10;
    const MENU_MASK_VK: u16 = 0xE8;
    const PBT_APMRESUMESUSPEND: usize = 0x7;
    const PBT_APMRESUMEAUTOMATIC: usize = 0x12;

    enum WorkerCommand {
        Register {
            binding_id: String,
            hotkey_string: String,
            shortcut: ParsedMediaShortcut,
            response: Sender<Result<(), String>>,
        },
        Unregister {
            binding_id: String,
            response: Sender<Result<(), String>>,
        },
        Event(RawMediaKeyEvent),
        Shutdown,
    }

    struct HookContext {
        worker_sender: Sender<WorkerCommand>,
        bindings: Arc<Mutex<Vec<ParsedMediaShortcut>>>,
        swallowed_keys: HashSet<MediaKey>,
    }

    thread_local! {
        static HOOK_CONTEXT: RefCell<Option<HookContext>> = const { RefCell::new(None) };
        static REINSTALL_REQUESTED: Cell<bool> = const { Cell::new(false) };
    }

    fn read_async_modifiers() -> ModifierMask {
        const KEYS: [(VIRTUAL_KEY, ModifierMask); 8] = [
            (VK_LCONTROL, ModifierMask::CTRL_LEFT),
            (VK_RCONTROL, ModifierMask::CTRL_RIGHT),
            (VK_LSHIFT, ModifierMask::SHIFT_LEFT),
            (VK_RSHIFT, ModifierMask::SHIFT_RIGHT),
            (VK_LMENU, ModifierMask::ALT_LEFT),
            (VK_RMENU, ModifierMask::ALT_RIGHT),
            (VK_LWIN, ModifierMask::WIN_LEFT),
            (VK_RWIN, ModifierMask::WIN_RIGHT),
        ];

        let mut held = ModifierMask::EMPTY;
        for (vk, bit) in KEYS {
            if unsafe { GetAsyncKeyState(vk.0 as i32) } as u16 & 0x8000 != 0 {
                held = held.union(bit);
            }
        }
        held
    }

    fn send_menu_mask() {
        let inputs = [
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(MENU_MASK_VK),
                        wScan: 0,
                        dwFlags: KEYBD_EVENT_FLAGS(0),
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(MENU_MASK_VK),
                        wScan: 0,
                        dwFlags: KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
        ];
        unsafe {
            let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
        }
    }

    unsafe extern "system" fn media_keyboard_hook_proc(
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if code < 0 {
            return CallNextHookEx(None, code, wparam, lparam);
        }

        let kb_struct = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let Some(media_key) = MediaKey::from_windows_vk(kb_struct.vkCode as u16) else {
            return CallNextHookEx(None, code, wparam, lparam);
        };

        let is_key_down = match wparam.0 as u32 {
            WM_KEYDOWN | WM_SYSKEYDOWN => true,
            WM_KEYUP | WM_SYSKEYUP => false,
            _ => return CallNextHookEx(None, code, wparam, lparam),
        };

        let held_modifiers = read_async_modifiers();
        let is_down_only =
            is_key_down && is_windows_down_only_media_event(kb_struct.scanCode, kb_struct.flags.0);

        let mut should_block = false;
        let mut needs_menu_mask = false;

        HOOK_CONTEXT.with(|ctx_cell| {
            let mut ctx_ref = ctx_cell.borrow_mut();
            let Some(ctx) = ctx_ref.as_mut() else {
                return;
            };

            let matched = if let Ok(bindings) = ctx.bindings.lock() {
                if is_key_down {
                    // A held key stays ours even if its modifiers were let go first.
                    (!is_down_only && ctx.swallowed_keys.contains(&media_key))
                        || bindings
                            .iter()
                            .any(|b| b.key == media_key && b.modifiers.matches(held_modifiers))
                } else {
                    ctx.swallowed_keys.remove(&media_key)
                        || bindings
                            .iter()
                            .any(|b| b.key == media_key && b.modifiers.matches(held_modifiers))
                }
            } else {
                false
            };

            if matched {
                should_block = true;
                if is_key_down && !is_down_only {
                    ctx.swallowed_keys.insert(media_key);
                }
                if is_key_down && held_modifiers.intersects_menu_modifiers() {
                    needs_menu_mask = true;
                }
                let _ = ctx.worker_sender.send(WorkerCommand::Event(RawMediaKeyEvent {
                    key: media_key,
                    modifiers: held_modifiers,
                    is_key_down,
                    is_down_only,
                }));
            }
        });

        if needs_menu_mask {
            send_menu_mask();
        }

        if should_block {
            LRESULT(1)
        } else {
            CallNextHookEx(None, code, wparam, lparam)
        }
    }

    unsafe extern "system" fn watcher_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_POWERBROADCAST
            && matches!(wparam.0, PBT_APMRESUMESUSPEND | PBT_APMRESUMEAUTOMATIC)
        {
            REINSTALL_REQUESTED.with(|flag| flag.set(true));
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    unsafe fn create_watcher_window() -> Option<HWND> {
        let class_name: Vec<u16> = "AivoRelayMediaKeyWatcher\0".encode_utf16().collect();
        let wnd_class = WNDCLASSW {
            lpfnWndProc: Some(watcher_wndproc),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wnd_class);

        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            PCWSTR(class_name.as_ptr()),
            PCWSTR::null(),
            WINDOW_STYLE::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )
        .ok()
    }

    unsafe fn reinstall_hook(kb_hook: &mut HHOOK) -> bool {
        let Ok(new_hook) =
            SetWindowsHookExW(WH_KEYBOARD_LL, Some(media_keyboard_hook_proc), None, 0)
        else {
            return false;
        };
        let _ = UnhookWindowsHookEx(*kb_hook);
        *kb_hook = new_hook;
        true
    }

    struct RunningMediaHook {
        worker_sender: Sender<WorkerCommand>,
        hook_running: Arc<AtomicBool>,
        hook_thread: Option<JoinHandle<()>>,
        worker_thread: Option<JoinHandle<()>>,
    }

    impl RunningMediaHook {
        fn start(app: AppHandle) -> Result<Self, String> {
            let (worker_tx, worker_rx) = mpsc::channel::<WorkerCommand>();
            let bindings = Arc::new(Mutex::new(Vec::<ParsedMediaShortcut>::new()));
            let hook_running = Arc::new(AtomicBool::new(true));

            let (hook_ready_tx, hook_ready_rx) = mpsc::channel::<Result<(), String>>();
            let hook_sender = worker_tx.clone();
            let hook_bindings = Arc::clone(&bindings);
            let hook_running_thread = Arc::clone(&hook_running);

            let hook_thread = thread::Builder::new()
                .name("windows-media-key-hook".into())
                .spawn(move || {
                    Self::hook_thread_main(
                        hook_sender,
                        hook_bindings,
                        hook_running_thread,
                        hook_ready_tx,
                    );
                })
                .map_err(|e| format!("Failed to spawn Windows media-key hook thread: {}", e))?;

            if let Err(e) = hook_ready_rx
                .recv_timeout(Duration::from_secs(5))
                .map_err(|e| format!("Windows media-key hook did not initialize: {}", e))
                .and_then(|ready| ready)
            {
                hook_running.store(false, Ordering::SeqCst);
                return Err(e);
            }

            // Actions run here, not on the worker: they may wait for the settings
            // lock while its holder waits for the worker to change a binding.
            let (dispatch_tx, dispatch_rx) = mpsc::channel::<MediaKeyDispatch>();
            if let Err(e) = thread::Builder::new()
                .name("windows-media-key-dispatch".into())
                .spawn(move || Self::dispatch_thread_main(app, dispatch_rx))
            {
                hook_running.store(false, Ordering::SeqCst);
                return Err(format!(
                    "Failed to spawn Windows media-key dispatch thread: {}",
                    e
                ));
            }

            let worker_bindings = Arc::clone(&bindings);
            let worker_thread = thread::Builder::new()
                .name("windows-media-key-worker".into())
                .spawn(move || {
                    Self::worker_thread_main(dispatch_tx, worker_rx, worker_bindings);
                })
                .map_err(|e| {
                    hook_running.store(false, Ordering::SeqCst);
                    format!("Failed to spawn Windows media-key worker thread: {}", e)
                })?;

            info!("Windows media-key shortcut interceptor started");

            Ok(Self {
                worker_sender: worker_tx,
                hook_running,
                hook_thread: Some(hook_thread),
                worker_thread: Some(worker_thread),
            })
        }

        fn hook_thread_main(
            worker_sender: Sender<WorkerCommand>,
            bindings: Arc<Mutex<Vec<ParsedMediaShortcut>>>,
            running: Arc<AtomicBool>,
            ready: Sender<Result<(), String>>,
        ) {
            HOOK_CONTEXT.with(|ctx| {
                *ctx.borrow_mut() = Some(HookContext {
                    worker_sender,
                    bindings,
                    swallowed_keys: HashSet::new(),
                });
            });

            let mut kb_hook = match unsafe {
                SetWindowsHookExW(WH_KEYBOARD_LL, Some(media_keyboard_hook_proc), None, 0)
            } {
                Ok(hook) => hook,
                Err(err) => {
                    let _ = ready.send(Err(format!(
                        "Failed to install Windows media-key hook: {}",
                        err
                    )));
                    HOOK_CONTEXT.with(|ctx| {
                        *ctx.borrow_mut() = None;
                    });
                    return;
                }
            };

            let watcher_hwnd = unsafe { create_watcher_window() };
            let _ = ready.send(Ok(()));

            let mut msg = MSG::default();
            while running.load(Ordering::SeqCst) {
                let mut should_quit = false;
                let mut should_reinstall = false;
                unsafe {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        if msg.message == WM_QUIT {
                            should_quit = true;
                            break;
                        }
                        if msg.message == WM_POWERBROADCAST
                            && matches!(
                                msg.wParam.0,
                                PBT_APMRESUMESUSPEND | PBT_APMRESUMEAUTOMATIC
                            )
                        {
                            should_reinstall = true;
                        }
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
                if should_quit {
                    break;
                }
                if should_reinstall || REINSTALL_REQUESTED.with(|flag| flag.replace(false)) {
                    unsafe {
                        if reinstall_hook(&mut kb_hook) {
                            info!("Re-armed Windows media-key hook after power resume");
                        } else {
                            warn!("Failed to re-arm Windows media-key hook after power resume");
                        }
                    }
                }
                unsafe {
                    let _ = MsgWaitForMultipleObjects(None, false, HOOK_LOOP_TIMEOUT_MS, QS_ALLINPUT);
                }
            }

            if let Some(hwnd) = watcher_hwnd {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            unsafe {
                let _ = UnhookWindowsHookEx(kb_hook);
            }
            HOOK_CONTEXT.with(|ctx| {
                *ctx.borrow_mut() = None;
            });
        }

        fn worker_thread_main(
            dispatcher: Sender<MediaKeyDispatch>,
            rx: Receiver<WorkerCommand>,
            shared_bindings: Arc<Mutex<Vec<ParsedMediaShortcut>>>,
        ) {
            let mut state = MediaKeyPulseState::new();

            loop {
                let cmd = match state.next_release_deadline() {
                    Some(deadline) => {
                        let wait = deadline.saturating_duration_since(Instant::now());
                        match rx.recv_timeout(wait) {
                            Ok(cmd) => Some(cmd),
                            Err(RecvTimeoutError::Timeout) => None,
                            Err(RecvTimeoutError::Disconnected) => break,
                        }
                    }
                    None => match rx.recv() {
                        Ok(cmd) => Some(cmd),
                        Err(_) => break,
                    },
                };

                let now = Instant::now();
                let mut dispatches = state.poll_expired(now);

                if let Some(cmd) = cmd {
                    match cmd {
                        WorkerCommand::Register {
                            binding_id,
                            hotkey_string,
                            shortcut,
                            response,
                        } => {
                            let result = state.register(binding_id, hotkey_string, shortcut);
                            if result.is_ok() {
                                if let Ok(mut guard) = shared_bindings.lock() {
                                    *guard = state.shortcuts_snapshot();
                                }
                            }
                            let _ = response.send(result);
                        }
                        WorkerCommand::Unregister {
                            binding_id,
                            response,
                        } => {
                            dispatches.extend(state.unregister(&binding_id));
                            if let Ok(mut guard) = shared_bindings.lock() {
                                *guard = state.shortcuts_snapshot();
                            }
                            let _ = response.send(Ok(()));
                        }
                        WorkerCommand::Event(raw_event) => {
                            dispatches.extend(state.on_event(raw_event, Instant::now()));
                        }
                        WorkerCommand::Shutdown => break,
                    }
                }

                for dispatch in dispatches {
                    let _ = dispatcher.send(dispatch);
                }
            }
        }

        fn dispatch_thread_main(app: AppHandle, rx: Receiver<MediaKeyDispatch>) {
            for dispatch in rx {
                debug!(
                    "Windows media-key event: binding='{}', hotkey='{}', pressed={}, down_only={}",
                    dispatch.binding_id,
                    dispatch.hotkey_string,
                    dispatch.pressed,
                    dispatch.is_down_only_pulse
                );
                let result = catch_unwind(AssertUnwindSafe(|| {
                    crate::shortcut::handle_media_key_shortcut_event(
                        &app,
                        &dispatch.binding_id,
                        &dispatch.hotkey_string,
                        dispatch.pressed,
                        dispatch.is_down_only_pulse,
                    );
                }));
                if result.is_err() {
                    error!(
                        "Windows media-key dispatch panicked for binding '{}'",
                        dispatch.binding_id
                    );
                }
            }
        }
    }

    impl Drop for RunningMediaHook {
        fn drop(&mut self) {
            self.hook_running.store(false, Ordering::SeqCst);
            let _ = self.worker_sender.send(WorkerCommand::Shutdown);
            if let Some(handle) = self.hook_thread.take() {
                let _ = handle.join();
            }
            if let Some(handle) = self.worker_thread.take() {
                let _ = handle.join();
            }
        }
    }

    /// Managed Tauri state for Windows media-key shortcuts. Threads are started
    /// lazily on the first registered media-key binding and stopped with the last
    /// one, so users without media shortcuts incur zero overhead. `running` stays
    /// locked for a whole register/unregister, so neither sees a stopping hook.
    #[derive(Default)]
    pub struct WindowsMediaKeyState {
        running: Mutex<Option<RunningMediaHook>>,
        registered_bindings: Mutex<HashSet<String>>,
    }

    impl WindowsMediaKeyState {
        fn stop_if_unused(&self, running: &mut Option<RunningMediaHook>) {
            let unused = self
                .registered_bindings
                .lock()
                .is_ok_and(|registered| registered.is_empty());
            if unused {
                *running = None;
            }
        }

        fn register(&self, app: &AppHandle, binding: &ShortcutBinding) -> Result<(), String> {
            let shortcut = parse_media_shortcut(&binding.current_binding).ok_or_else(|| {
                format!(
                    "Shortcut '{}' is not a valid media-key shortcut",
                    binding.current_binding
                )
            })?;

            {
                let registered = self
                    .registered_bindings
                    .lock()
                    .map_err(|_| "Failed to lock Windows media-key registry".to_string())?;
                if registered.contains(&binding.id) {
                    return Err(format!(
                        "Media-key shortcut '{}' is already registered",
                        binding.id
                    ));
                }
            }

            let mut guard = self
                .running
                .lock()
                .map_err(|_| "Failed to lock Windows media-key state".to_string())?;
            if guard.is_none() {
                *guard = Some(RunningMediaHook::start(app.clone())?);
            }
            let (tx, rx) = mpsc::channel();
            guard
                .as_ref()
                .expect("initialized above")
                .worker_sender
                .send(WorkerCommand::Register {
                    binding_id: binding.id.clone(),
                    hotkey_string: binding.current_binding.clone(),
                    shortcut,
                    response: tx,
                })
                .map_err(|_| "Failed to send Windows media-key register command".to_string())?;

            let registered = rx
                .recv()
                .map_err(|_| "Failed to receive Windows media-key register response".to_string())
                .and_then(|result| result);
            if let Err(e) = registered {
                self.stop_if_unused(&mut guard);
                return Err(e);
            }

            self.registered_bindings
                .lock()
                .map_err(|_| "Failed to lock Windows media-key registry".to_string())?
                .insert(binding.id.clone());

            info!(
                "Registered Windows media-key shortcut '{}' as '{}'",
                binding.id, binding.current_binding
            );
            Ok(())
        }

        fn unregister(&self, binding_id: &str) -> Result<(), String> {
            let mut guard = self
                .running
                .lock()
                .map_err(|_| "Failed to lock Windows media-key state".to_string())?;

            if let Some(running) = guard.as_ref() {
                let (tx, rx) = mpsc::channel();
                running
                    .worker_sender
                    .send(WorkerCommand::Unregister {
                        binding_id: binding_id.to_string(),
                        response: tx,
                    })
                    .map_err(|_| {
                        "Failed to send Windows media-key unregister command".to_string()
                    })?;
                rx.recv().map_err(|_| {
                    "Failed to receive Windows media-key unregister response".to_string()
                })??;
            }

            self.registered_bindings
                .lock()
                .map_err(|_| "Failed to lock Windows media-key registry".to_string())?
                .remove(binding_id);
            self.stop_if_unused(&mut guard);

            debug!("Unregistered Windows media-key shortcut '{}'", binding_id);
            Ok(())
        }

        fn is_registered(&self, binding_id: &str) -> bool {
            self.registered_bindings
                .lock()
                .map(|registered| registered.contains(binding_id))
                .unwrap_or(false)
        }
    }

    pub fn register_shortcut(app: &AppHandle, binding: ShortcutBinding) -> Result<(), String> {
        let state = app
            .try_state::<WindowsMediaKeyState>()
            .ok_or_else(|| "Windows media-key state is not initialized".to_string())?;
        state.register(app, &binding)
    }

    pub fn unregister_shortcut(app: &AppHandle, binding_id: &str) -> Result<(), String> {
        let state = app
            .try_state::<WindowsMediaKeyState>()
            .ok_or_else(|| "Windows media-key state is not initialized".to_string())?;
        state.unregister(binding_id)
    }

    pub fn is_registered(app: &AppHandle, binding_id: &str) -> bool {
        app.try_state::<WindowsMediaKeyState>()
            .map(|state| state.is_registered(binding_id))
            .unwrap_or(false)
    }
}

#[cfg(target_os = "windows")]
pub use windows_backend::{
    is_registered, register_shortcut, unregister_shortcut, WindowsMediaKeyState,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_media_keys_across_engine_and_browser_spellings() {
        assert_eq!(MediaKey::from_token("playpause"), Some(MediaKey::PlayPause));
        assert_eq!(
            MediaKey::from_token("MediaPlayPause"),
            Some(MediaKey::PlayPause)
        );
        assert_eq!(MediaKey::from_token("stop"), Some(MediaKey::Stop));
        assert_eq!(MediaKey::from_token("MediaStop"), Some(MediaKey::Stop));
        assert_eq!(MediaKey::from_token("prevtrack"), Some(MediaKey::PrevTrack));
        assert_eq!(
            MediaKey::from_token("MediaTrackPrevious"),
            Some(MediaKey::PrevTrack)
        );
        assert_eq!(
            MediaKey::from_token("MediaTrackPrev"),
            Some(MediaKey::PrevTrack)
        );
        assert_eq!(MediaKey::from_token("nexttrack"), Some(MediaKey::NextTrack));
        assert_eq!(
            MediaKey::from_token("MediaTrackNext"),
            Some(MediaKey::NextTrack)
        );
        assert_eq!(MediaKey::from_token("pause"), None);
        assert_eq!(MediaKey::from_token("space"), None);
    }

    #[test]
    fn normalizes_media_shortcuts_for_tauri_and_handy_keys() {
        assert_eq!(
            normalize_shortcut_for_tauri("playpause"),
            "mediaplaypause"
        );
        assert_eq!(
            normalize_shortcut_for_tauri("Ctrl+PlayPause"),
            "Ctrl+mediaplaypause"
        );
        assert_eq!(
            normalize_shortcut_for_tauri("ctrl+shift+prevtrack"),
            "ctrl+shift+mediatrackprevious"
        );
        assert_eq!(
            normalize_shortcut_for_tauri("nexttrack"),
            "mediatracknext"
        );
        assert_eq!(normalize_shortcut_for_tauri("stop"), "mediastop");
        assert_eq!(normalize_shortcut_for_tauri("ctrl+space"), "ctrl+space");

        assert_eq!(
            normalize_media_token_for_handy_keys("MediaPlayPause"),
            Some("playpause")
        );
        assert_eq!(
            normalize_media_token_for_handy_keys("MediaTrackPrevious"),
            Some("prevtrack")
        );
        assert_eq!(
            normalize_media_token_for_handy_keys("MediaTrackNext"),
            Some("nexttrack")
        );
        assert_eq!(
            normalize_media_token_for_handy_keys("MediaStop"),
            Some("stop")
        );
        assert_eq!(normalize_media_token_for_handy_keys("space"), None);
    }

    #[test]
    fn parses_media_shortcuts_with_generic_and_side_specific_modifiers() {
        let plain = parse_media_shortcut("MediaPlayPause").unwrap();
        assert_eq!(plain.key, MediaKey::PlayPause);
        assert_eq!(plain.modifiers, ModifierMask::EMPTY);
        assert!(plain.modifiers.matches(ModifierMask::EMPTY));
        assert!(!plain.modifiers.matches(ModifierMask::CTRL_LEFT));

        let generic_ctrl = parse_media_shortcut("Ctrl+PlayPause").unwrap();
        assert_eq!(generic_ctrl.key, MediaKey::PlayPause);
        assert!(generic_ctrl.modifiers.matches(ModifierMask::CTRL_LEFT));
        assert!(generic_ctrl.modifiers.matches(ModifierMask::CTRL_RIGHT));
        assert!(!generic_ctrl.modifiers.matches(ModifierMask::EMPTY));

        let left_ctrl = parse_media_shortcut("ctrl_left+shift_right+nexttrack").unwrap();
        assert_eq!(left_ctrl.key, MediaKey::NextTrack);
        assert!(left_ctrl
            .modifiers
            .matches(ModifierMask::CTRL_LEFT.union(ModifierMask::SHIFT_RIGHT)));
        assert!(!left_ctrl
            .modifiers
            .matches(ModifierMask::CTRL_RIGHT.union(ModifierMask::SHIFT_RIGHT)));

        assert!(parse_media_shortcut("ctrl+space").is_none());
        assert!(parse_media_shortcut("playpause+nexttrack").is_none());
        assert!(parse_media_shortcut("ctrl+shift").is_none());
        assert!(parse_media_shortcut("").is_none());
    }

    #[test]
    fn classifies_windows_bluetooth_vs_physical_media_events() {
        // AirPods / Bluetooth AVRCP: scan = 0x00, flags = LLKHF_INJECTED (0x10)
        assert!(is_windows_down_only_media_event(0x00, 0x10));
        // Zero scancode without explicit injected flag still counts as down-only
        assert!(is_windows_down_only_media_event(0x00, 0x00));
        // Physical laptop/USB keyboard Play/Pause: scan = 0x22, flags = LLKHF_EXTENDED (0x01)
        assert!(!is_windows_down_only_media_event(0x22, 0x01));
    }

    #[test]
    fn bluetooth_down_only_taps_toggle_repeatedly_without_latching() {
        let mut state = MediaKeyPulseState::new();
        let shortcut = parse_media_shortcut("playpause").unwrap();
        state
            .register("transcribe".into(), "playpause".into(), shortcut)
            .unwrap();

        let t0 = Instant::now();
        let bt_down = RawMediaKeyEvent {
            key: MediaKey::PlayPause,
            modifiers: ModifierMask::EMPTY,
            is_key_down: true,
            is_down_only: true,
        };

        // Tap 1 (start dictation): fires immediately, arms short synthetic release.
        let ev1 = state.on_event(bt_down, t0);
        assert_eq!(
            ev1,
            vec![MediaKeyDispatch {
                binding_id: "transcribe".into(),
                hotkey_string: "playpause".into(),
                pressed: true,
                is_down_only_pulse: true,
            }]
        );
        assert_eq!(
            state.next_release_deadline(),
            Some(t0 + DOWN_ONLY_PULSE_RELEASE_DELAY)
        );

        // Before the pulse finishes, no synthetic release yet.
        assert!(state
            .poll_expired(t0 + DOWN_ONLY_PULSE_RELEASE_DELAY - Duration::from_millis(1))
            .is_empty());

        // Pulse expires: emits synthetic release and unlatches.
        let rel1 = state.poll_expired(t0 + DOWN_ONLY_PULSE_RELEASE_DELAY);
        assert_eq!(
            rel1,
            vec![MediaKeyDispatch {
                binding_id: "transcribe".into(),
                hotkey_string: "playpause".into(),
                pressed: false,
                is_down_only_pulse: true,
            }]
        );
        assert!(state.next_release_deadline().is_none());

        // Tap 2 (stop dictation) 300 ms later: fires cleanly!
        let t1 = t0 + Duration::from_millis(300);
        let ev2 = state.on_event(bt_down, t1);
        assert_eq!(ev2.len(), 1);
        assert!(ev2[0].pressed);
        assert!(ev2[0].is_down_only_pulse);

        // Tap 3 after synthetic release: starts again cleanly!
        let _ = state.poll_expired(t1 + DOWN_ONLY_PULSE_RELEASE_DELAY);
        let t2 = t1 + Duration::from_secs(2);
        let ev3 = state.on_event(bt_down, t2);
        assert_eq!(ev3.len(), 1);
        assert!(ev3[0].pressed);
    }

    #[test]
    fn bluetooth_bounce_within_pulse_window_is_suppressed() {
        let mut state = MediaKeyPulseState::new();
        let shortcut = parse_media_shortcut("playpause").unwrap();
        state
            .register("transcribe".into(), "playpause".into(), shortcut)
            .unwrap();

        let t0 = Instant::now();
        let bt_down = RawMediaKeyEvent {
            key: MediaKey::PlayPause,
            modifiers: ModifierMask::EMPTY,
            is_key_down: true,
            is_down_only: true,
        };

        assert_eq!(state.on_event(bt_down, t0).len(), 1);
        // Duplicate bounce 15 ms later must not double-trigger, and extends release.
        let t_bounce = t0 + Duration::from_millis(15);
        assert!(state.on_event(bt_down, t_bounce).is_empty());
        assert_eq!(
            state.next_release_deadline(),
            Some(t_bounce + DOWN_ONLY_PULSE_RELEASE_DELAY)
        );

        let rel = state.poll_expired(t_bounce + DOWN_ONLY_PULSE_RELEASE_DELAY);
        assert_eq!(rel.len(), 1);
        assert!(!rel[0].pressed);
    }

    #[test]
    fn physical_keyboard_hold_suppresses_auto_repeats_and_releases_on_real_keyup() {
        let mut state = MediaKeyPulseState::new();
        let shortcut = parse_media_shortcut("playpause").unwrap();
        state
            .register("transcribe".into(), "playpause".into(), shortcut)
            .unwrap();

        let t0 = Instant::now();
        let phys_down = RawMediaKeyEvent {
            key: MediaKey::PlayPause,
            modifiers: ModifierMask::EMPTY,
            is_key_down: true,
            is_down_only: false,
        };
        let phys_up = RawMediaKeyEvent {
            key: MediaKey::PlayPause,
            modifiers: ModifierMask::EMPTY,
            is_key_down: false,
            is_down_only: false,
        };

        // Initial press fires once with is_down_only_pulse = false.
        let down = state.on_event(phys_down, t0);
        assert_eq!(
            down,
            vec![MediaKeyDispatch {
                binding_id: "transcribe".into(),
                hotkey_string: "playpause".into(),
                pressed: true,
                is_down_only_pulse: false,
            }]
        );

        // Simulate holding the physical key for 2.5 seconds with OS auto-repeat
        // starting at 500 ms and firing every 30 ms.
        let mut t = t0 + Duration::from_millis(500);
        while t < t0 + Duration::from_millis(2500) {
            assert!(state.poll_expired(t).is_empty());
            assert!(state.on_event(phys_down, t).is_empty());
            t += Duration::from_millis(30);
        }

        // Real key-up releases cleanly and clears the watchdog.
        let up = state.on_event(phys_up, t);
        assert_eq!(
            up,
            vec![MediaKeyDispatch {
                binding_id: "transcribe".into(),
                hotkey_string: "playpause".into(),
                pressed: false,
                is_down_only_pulse: false,
            }]
        );
        assert!(state.next_release_deadline().is_none());
        assert!(state.poll_expired(t + Duration::from_secs(10)).is_empty());
    }

    #[test]
    fn non_injected_device_without_keyup_unlatches_via_safety_watchdog() {
        let mut state = MediaKeyPulseState::new();
        let shortcut = parse_media_shortcut("playpause").unwrap();
        state
            .register("transcribe".into(), "playpause".into(), shortcut)
            .unwrap();

        let t0 = Instant::now();
        let down = RawMediaKeyEvent {
            key: MediaKey::PlayPause,
            modifiers: ModifierMask::EMPTY,
            is_key_down: true,
            is_down_only: false,
        };

        assert_eq!(state.on_event(down, t0).len(), 1);
        assert!(state
            .poll_expired(t0 + Duration::from_secs(60))
            .is_empty());

        // Safety watchdog fires once neither a key-up nor a repeat arrives for long.
        let expired = state.poll_expired(t0 + PHYSICAL_STUCK_MEDIA_RELEASE_DELAY);
        assert_eq!(expired.len(), 1);
        assert!(!expired[0].pressed);
        assert!(state.next_release_deadline().is_none());
    }

    #[test]
    fn modifier_plus_media_key_releases_even_if_modifier_released_first() {
        let mut state = MediaKeyPulseState::new();
        let shortcut = parse_media_shortcut("ctrl+playpause").unwrap();
        state
            .register("transcribe".into(), "ctrl+playpause".into(), shortcut)
            .unwrap();

        let t0 = Instant::now();
        let down = RawMediaKeyEvent {
            key: MediaKey::PlayPause,
            modifiers: ModifierMask::CTRL_LEFT,
            is_key_down: true,
            is_down_only: false,
        };
        assert_eq!(state.on_event(down, t0).len(), 1);

        // User releases Ctrl before releasing Play/Pause.
        let up_without_ctrl = RawMediaKeyEvent {
            key: MediaKey::PlayPause,
            modifiers: ModifierMask::EMPTY,
            is_key_down: false,
            is_down_only: false,
        };
        let rel = state.on_event(up_without_ctrl, t0 + Duration::from_millis(100));
        assert_eq!(rel.len(), 1);
        assert!(!rel[0].pressed);
    }

    #[test]
    fn repeats_after_modifier_release_keep_the_key_held() {
        let mut state = MediaKeyPulseState::new();
        for (id, raw) in [("transcribe", "ctrl+playpause"), ("other", "playpause")] {
            state
                .register(id.into(), raw.into(), parse_media_shortcut(raw).unwrap())
                .unwrap();
        }
        let t0 = Instant::now();
        let mut down = RawMediaKeyEvent {
            key: MediaKey::PlayPause,
            modifiers: ModifierMask::CTRL_LEFT,
            is_key_down: true,
            is_down_only: false,
        };
        assert_eq!(state.on_event(down, t0)[0].binding_id, "transcribe");

        // Repeats without Ctrl neither press the plain binding nor release this one.
        down.modifiers = ModifierMask::EMPTY;
        for ms in (500..3000).step_by(30) {
            assert!(state.on_event(down, t0 + Duration::from_millis(ms)).is_empty());
        }

        let up = RawMediaKeyEvent { is_key_down: false, ..down };
        let released = state.on_event(up, t0 + Duration::from_secs(4));
        assert_eq!(released.len(), 1);
        assert_eq!(released[0].binding_id, "transcribe");
    }

    #[test]
    fn new_press_after_a_lost_key_up_releases_then_presses() {
        let mut state = MediaKeyPulseState::new();
        state
            .register(
                "transcribe".into(),
                "playpause".into(),
                parse_media_shortcut("playpause").unwrap(),
            )
            .unwrap();
        let t0 = Instant::now();
        let down = RawMediaKeyEvent {
            key: MediaKey::PlayPause,
            modifiers: ModifierMask::EMPTY,
            is_key_down: true,
            is_down_only: false,
        };
        assert_eq!(state.on_event(down, t0).len(), 1);
        let pressed: Vec<bool> = state
            .on_event(down, t0 + Duration::from_secs(5))
            .iter()
            .map(|dispatch| dispatch.pressed)
            .collect();
        assert_eq!(pressed, [false, true]);
    }

    #[test]
    fn unregister_clears_active_latch_and_rejects_duplicates() {
        let mut state = MediaKeyPulseState::new();
        let shortcut = parse_media_shortcut("playpause").unwrap();
        state
            .register("transcribe".into(), "playpause".into(), shortcut)
            .unwrap();
        assert!(state
            .register(
                "other".into(),
                "MediaPlayPause".into(),
                parse_media_shortcut("MediaPlayPause").unwrap()
            )
            .is_err());

        let t0 = Instant::now();
        let down = RawMediaKeyEvent {
            key: MediaKey::PlayPause,
            modifiers: ModifierMask::EMPTY,
            is_key_down: true,
            is_down_only: true,
        };
        assert_eq!(state.on_event(down, t0).len(), 1);

        // A held binding hands back its release; an idle one has nothing to release.
        let release = state.unregister("transcribe").expect("release of the held key");
        assert_eq!(release.binding_id, "transcribe");
        assert!(!release.pressed);
        assert!(state.unregister("transcribe").is_none());
        assert!(state.shortcuts_snapshot().is_empty());
        assert!(state.next_release_deadline().is_none());
        assert!(state
            .poll_expired(t0 + Duration::from_secs(5))
            .is_empty());
    }
}
