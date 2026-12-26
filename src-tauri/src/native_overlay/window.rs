//! All HWND and GDI work runs on the existing UI thread. Only levels() is
//! called from audio. One latest-value slot replaces a queue of audio events.
use super::paint::{metrics, Metrics, Painter, Phase};
use super::surface::{self, Surface};
use super::{painter, Look};
use once_cell::sync::OnceCell;
use std::cell::RefCell;
use std::sync::{LazyLock, Mutex};
use std::time::Instant;
use windows::core::{w, Error, Result};
use windows::Win32::Foundation::{E_FAIL, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, WTSUnRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
};
use windows::Win32::UI::WindowsAndMessaging::*;

pub(crate) const FADE_MS: u64 = 145;
const WAKE: u32 = WM_APP + 1;
const REFRESH: u32 = WM_APP + 2;
const CLOSE: u32 = WM_APP + 3;
const TIMER: usize = 1;
const PRESENT_RETRIES: u8 = 3;
type Levels = [f32; 16];
/// The point is the center of the visible overlay, which keeps its monitor.
type Place = Box<dyn Fn(Metrics, Option<POINT>) -> Option<(POINT, f32)>>;
type Demo = Box<dyn Fn() -> bool>;

struct Input {
    hwnd: isize,
    awake: bool,
    values: Levels,
}

static INPUT: Mutex<Option<Input>> = Mutex::new(None);

pub(crate) fn levels(values: &[f32]) {
    let Ok(mut slot) = INPUT.try_lock() else { return };
    let Some(input) = slot.as_mut() else { return };
    let Ok(values) = <&Levels>::try_from(values) else { return };
    // Noise below the painter's threshold must not wake a settled window.
    let values = values.map(super::paint::audible_level);
    if input.values == values {
        return;
    }
    input.values = values;
    if !input.awake {
        let hwnd = HWND(input.hwnd as _);
        input.awake = unsafe { PostMessageW(Some(hwnd), WAKE, WPARAM(0), LPARAM(0)).is_ok() };
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Overlay>> = const { RefCell::new(None) };
}

struct Overlay {
    hwnd: HWND,
    look: Look,
    phase: Phase,
    recording: Option<u64>,
    text: String,
    place: Place,
    demo: Option<(Instant, Demo)>,
    painter: Painter,
    surface: Option<Surface>,
    pos: POINT,
    scale: f32,
    center: Option<POINT>,
    last: Instant,
    alpha: u8,
    exiting: bool,
    timer: bool,
    failed_presents: u8,
}

impl Overlay {
    fn restyle(&mut self, look: Look) {
        if self.look != look {
            self.painter.restyle(look.0, look.1);
            self.look = look;
        }
    }

    fn layout(&mut self) -> Result<bool> {
        let geometry = |width| {
            (self.place)(metrics(self.look.0, self.phase, width), self.center)
                // Monitors can be missing for a moment during sleep or a display change.
                .or_else(|| self.surface.as_ref().map(|_| (self.pos, self.scale)))
        };
        let Some((mut pos, scale)) = geometry(0) else {
            // Keep the hidden HWND for the next display/session notification.
            // A demo has no subsequent hide request, so don't retain it.
            return Ok(self.demo.is_none() && !self.exiting);
        };
        self.painter.reduced_motion = reduced_motion();
        self.painter.set_scale(scale);
        self.painter.update(0., self.phase, &[]);
        if self.phase.has_text() {
            let width = surface::set_text(&mut self.painter, &self.text, scale)?;
            if let Some((origin, _)) = geometry(width) {
                pos = origin;
            }
        }
        self.pos = pos;
        self.scale = scale;
        let size = self.painter.pixel_size();
        self.center = Some(POINT { x: pos.x + size.0 as i32 / 2, y: pos.y + size.1 as i32 / 2 });
        if let Some(surface) = self.surface.as_mut() {
            surface.resize(size)?;
        } else {
            self.surface = Some(Surface::new(size)?);
        }
        self.painter.invalidate();
        self.failed_presents = 0;
        // A demo needs a timer to dismiss itself. A real presentation can
        // still show its static frame at full opacity if SetTimer fails.
        self.set_timer(true);
        if !self.timer && self.demo.is_some() {
            return Err(Error::new(E_FAIL, "Failed to start native overlay demo timer"));
        }
        Ok(self.frame(true))
    }

    fn set_timer(&mut self, running: bool) {
        if self.timer == running {
            return;
        }
        unsafe {
            if running {
                // 32 ms can round up to three 15.6 ms Windows timer ticks.
                self.timer = SetTimer(Some(self.hwnd), TIMER, 30, None) != 0;
            } else {
                let _ = KillTimer(Some(self.hwnd), TIMER);
                self.timer = false;
            }
        }
    }

    // False means the exit has completed and the entire presentation can drop.
    fn frame(&mut self, layout: bool) -> bool {
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f32() * 1000.;
        self.last = now;
        let mut values = [0.; 16];
        if let Some((start, idle)) = &self.demo {
            if !idle() {
                return false;
            }
            let elapsed = (now - *start).as_secs_f32() * 1000.;
            if elapsed >= 4000. && !self.exiting {
                self.exiting = true;
            }
            values = super::speech(elapsed);
        } else if self.phase == Phase::Recording {
            if let Some(input) = INPUT.lock().unwrap().as_ref() {
                values = input.values;
            }
        }

        let step = if !self.timer || self.painter.reduced_motion { 255 } else { (255. * dt / FADE_MS as f32).round() as u8 };
        let alpha = if self.exiting {
            self.alpha.saturating_sub(step)
        } else {
            self.alpha.saturating_add(step).max(1)
        };
        if alpha == 0 {
            return false;
        }
        let surface = self.surface.as_mut().unwrap();
        self.painter.update(dt, self.phase, &values);
        let dirty = self.painter.render(surface.pixels());
        // A change to constant alpha affects the entire DIB, including its shadow.
        let alpha_changed = alpha != self.alpha;
        self.alpha = alpha;
        let retry = self.failed_presents != 0;
        if dirty.is_some() || alpha_changed || retry {
            // The DIB already contains every missed change. Upload it in full
            // on retry, even if the painter has since settled on a static frame.
            let damage = if alpha_changed || retry { None } else { dirty };
            let presented = surface.present(self.hwnd, self.pos, damage, alpha).and_then(|_| {
                if layout || retry {
                    unsafe {
                        SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW)?;
                    }
                }
                Ok(())
            });
            if let Err(error) = presented {
                if !retry {
                    log::warn!("Failed to present native overlay, retrying: {error}");
                }
                self.failed_presents = self.failed_presents.saturating_add(1);
                let retrying = self.failed_presents <= PRESENT_RETRIES;
                self.set_timer(retrying);
                // Don't poll an unavailable desktop. A new layout (including
                // unlock or RDP reconnect) will try again.
                return self.timer || (!self.exiting && self.demo.is_none());
            }
            self.failed_presents = 0;
        }
        let mut running = self.exiting || alpha < 255 || dirty.is_some() || self.demo.is_some();
        if !running && self.phase == Phase::Recording {
            // Don't lose a wakeup if a sample arrived while we were rendering.
            if let Some(input) = INPUT.lock().unwrap().as_mut() {
                running = input.values != values;
                input.awake = running;
            }
        }
        self.set_timer(running);
        true
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        *INPUT.lock().unwrap() = None;
        self.set_timer(false);
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            let _ = WTSUnRegisterSessionNotification(self.hwnd);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

pub(super) fn show(
    look: Look,
    phase: Phase,
    recording: Option<u64>,
    text: String,
    place: Place,
    demo: Option<Demo>,
) -> Result<()> {
    CURRENT.with_borrow_mut(|current| {
        if demo.is_some() && current.as_ref().is_some_and(|o| o.demo.is_none()) {
            return Err(Error::new(E_FAIL, "Overlay in use"));
        }
        let now = Instant::now();
        if current.is_none() {
            *current = Some(Overlay {
                hwnd: create_window()?, painter: painter(look, 1.), surface: None,
                pos: POINT::default(), scale: 1., center: None, last: now, alpha: 0, exiting: false, timer: false,
                failed_presents: 0, look, phase, recording, text, place, demo: demo.map(|f| (now, f)),
            });
        } else if let Some(o) = current.as_mut() {
            o.restyle(look);
            if o.exiting || o.demo.is_some() {
                o.center = None;
            }
            o.phase = phase;
            o.recording = recording;
            o.text = text;
            o.place = place;
            o.demo = demo.map(|f| (now, f));
            o.exiting = false;
        }
        *INPUT.lock().unwrap() = None;
        let o = current.as_mut().unwrap();
        match o.layout() {
            Ok(true) => Ok(()),
            result => {
                *current = None;
                result.map(|_| ())
            }
        }
    })
}

pub(crate) fn ready(id: u64) {
    CURRENT.with_borrow_mut(|current| {
        if let Some(o) = current {
            if o.phase == Phase::Arming && o.recording == Some(id) && !o.exiting {
                o.phase = Phase::Recording;
                o.last = Instant::now();
                let previous_size = o.painter.pixel_size();
                o.painter.update(0., o.phase, &[]);
                if previous_size != o.painter.pixel_size() && !o.layout().unwrap_or(false) {
                    *current = None;
                    return;
                }
                *INPUT.lock().unwrap() = Some(Input {
                    hwnd: o.hwnd.0 as isize, awake: true, values: [0.; 16],
                });
                o.set_timer(o.surface.is_some());
            }
        }
    });
}

pub(super) fn presenting() -> bool {
    CURRENT.with_borrow(|current| current.as_ref().is_some_and(|o| !o.exiting && o.demo.is_none()))
}

pub(crate) fn dismiss_demo() {
    CURRENT.with_borrow_mut(|current| {
        if current.as_ref().is_some_and(|o| o.demo.is_some()) {
            *current = None;
        }
    });
}

pub(super) fn hide(immediate: bool) {
    CURRENT.with_borrow_mut(|current| {
        if immediate || current.as_ref().is_some_and(|o| o.surface.is_none() || o.painter.reduced_motion) {
            *current = None;
        } else if let Some(o) = current {
            if !o.exiting {
                o.exiting = true;
                o.last = Instant::now();
                o.set_timer(true);
                if !o.timer {
                    *current = None;
                }
            }
        }
    });
}

pub(super) fn refresh(look: Option<Look>) {
    CURRENT.with_borrow_mut(|current| {
        if let Some(o) = current {
            if let Some(look) = look.filter(|look| *look != o.look) {
                o.restyle(look);
                if let Some((start, _)) = o.demo.as_mut() {
                    *start = Instant::now();
                    o.exiting = false;
                }
            }
            if !o.layout().unwrap_or(false) {
                *current = None;
            }
        }
    });
}

fn reduced_motion() -> bool {
    let mut animate = windows::core::BOOL(1);
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION, 0, Some(std::ptr::from_mut(&mut animate).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default(),
        ).is_ok() && !animate.as_bool()
    }
}

fn create_window() -> Result<HWND> {
    static CLASS: OnceCell<()> = OnceCell::new();
    unsafe {
        let module = GetModuleHandleW(None)?.into();
        let name = w!("AivoRelay.NativeRecordingOverlay");
        CLASS.get_or_try_init(|| {
            let atom = RegisterClassW(&WNDCLASSW {
                hInstance: module,
                lpszClassName: name,
                lpfnWndProc: Some(wnd_proc),
                ..Default::default()
            });
            if atom == 0 { Err(Error::from_win32()) } else { Ok(()) }
        })?;
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            name, w!(""), WS_POPUP, 0, 0, 0, 0, None, None, Some(module), None,
        )?;
        let _ = WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION);
        Ok(hwnd)
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    static TASKBAR_CREATED: LazyLock<u32> = LazyLock::new(|| unsafe {
        RegisterWindowMessageW(w!("TaskbarCreated"))
    });
    match msg {
        WM_NCHITTEST => return LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER | WAKE => CURRENT.with_borrow_mut(|current| {
            if let Some(o) = current {
                if o.hwnd != hwnd {
                    return;
                }
                if msg == WAKE {
                    if !o.timer {
                        // The attack starts now, not at the last frame before silence.
                        o.last = Instant::now();
                        o.set_timer(o.surface.is_some());
                    }
                } else if wp.0 == TIMER && o.timer && !o.frame(false) {
                    *current = None;
                }
            }
        }),
        // UpdateLayeredWindow itself may synchronously trigger WM_DPICHANGED.
        WM_DPICHANGED | WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_DEVICECHANGE
        | WM_WTSSESSION_CHANGE | WM_POWERBROADCAST => {
            let _ = PostMessageW(Some(hwnd), REFRESH, WPARAM(0), LPARAM(0));
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        // Explorer recreated the taskbar. Recheck the work area and z-order
        // even for a settled recording with no animation timer.
        id if id >= 0xc000 && id == *TASKBAR_CREATED => {
            let _ = PostMessageW(Some(hwnd), REFRESH, WPARAM(0), LPARAM(0));
        }
        REFRESH => refresh(None),
        // May be sent while an overlay call still borrows CURRENT.
        WM_CLOSE => {
            let _ = PostMessageW(Some(hwnd), CLOSE, WPARAM(0), LPARAM(0));
        }
        CLOSE => hide(true),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    // INPUT is shared by the whole process.
    static SERIAL: Mutex<()> = Mutex::new(());

    fn present(phase: Phase, recording: Option<u64>, place: impl Fn(Option<POINT>) -> Option<POINT> + 'static) {
        show(
            (Default::default(), None), phase, recording, String::new(),
            Box::new(move |_, near| place(near).map(|p| (p, 1.))), None,
        ).unwrap();
    }

    fn overlay<T>(f: impl FnOnce(&mut Overlay) -> T) -> Option<T> {
        CURRENT.with_borrow_mut(|o| o.as_mut().map(f))
    }

    const OFFSCREEN: POINT = POINT { x: -20000, y: -20000 };

    #[test]
    fn refused_static_frame_retries_then_sleeps_until_refresh() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        present(Phase::Arming, None, |_| Some(OFFSCREEN));
        overlay(|o| unsafe {
            // A non-layered window refuses UpdateLayeredWindowIndirect.
            let style = GetWindowLongPtrW(o.hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(o.hwnd, GWL_EXSTYLE, style & !(WS_EX_LAYERED.0 as isize));
            o.alpha = 255;
            assert!(o.layout().unwrap());
            assert_eq!(o.failed_presents, 1);
            assert!(o.timer);
            SetWindowLongPtrW(o.hwnd, GWL_EXSTYLE, style);
            assert!(o.frame(false));
            assert_eq!(o.failed_presents, 0);
            assert!(!o.timer);

            SetWindowLongPtrW(o.hwnd, GWL_EXSTYLE, style & !(WS_EX_LAYERED.0 as isize));
            assert!(o.layout().unwrap());
            for _ in 0..PRESENT_RETRIES {
                assert!(o.frame(false));
            }
            assert!(!o.timer);
            SetWindowLongPtrW(o.hwnd, GWL_EXSTYLE, style);
        }).unwrap();
        refresh(None);
        assert_eq!(overlay(|o| o.failed_presents), Some(0));
        hide(true);
    }

    #[test]
    fn a_recording_started_without_a_display_recovers_at_the_new_scale() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let scale = Rc::new(Cell::new(None));
        let current = scale.clone();
        show(
            (Default::default(), None), Phase::Arming, Some(1), String::new(),
            Box::new(move |_, _| current.get().map(|s| (OFFSCREEN, s))), None,
        ).unwrap();
        ready(1);
        assert_eq!(overlay(|o| o.surface.is_none() && !o.timer), Some(true));
        scale.set(Some(1.));
        refresh(None);
        let (w, h) = overlay(|o| o.painter.pixel_size()).unwrap();
        scale.set(Some(2.));
        refresh(None);
        assert_eq!(overlay(|o| o.surface.as_mut().unwrap().pixels().len()), Some(4 * w * h));
        assert_eq!(overlay(|o| o.phase), Some(Phase::Recording));
        hide(true);
    }

    #[test]
    fn a_missing_monitor_keeps_the_overlay_where_it_was() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let available = Rc::new(Cell::new(true));
        let seen = available.clone();
        present(Phase::Processing, None, move |_| seen.get().then_some(OFFSCREEN));
        available.set(false);
        refresh(None);
        assert_eq!(overlay(|o| o.pos), Some(OFFSCREEN));
        hide(true);
        assert!(overlay(|_| ()).is_none());
    }

    #[test]
    fn a_visible_overlay_keeps_its_monitor_and_a_new_one_chooses_again() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let near = Rc::new(Cell::new(None));
        let show_at = |phase| {
            let near = near.clone();
            present(phase, None, move |p| { near.set(p); Some(OFFSCREEN) });
        };
        show_at(Phase::Arming);
        assert!(presenting());
        assert!(near.get().is_none());
        show_at(Phase::Processing);
        assert!(near.get().is_some_and(|p| p.x > OFFSCREEN.x && p.y > OFFSCREEN.y));
        hide(false);
        assert!(!presenting());
        show_at(Phase::Arming);
        assert!(near.get().is_none());
        assert_eq!(overlay(|o| o.exiting), Some(false));
        hide(true);
    }

    #[test]
    fn webview_takes_over_a_demo_before_its_next_frame() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        show(
            (Default::default(), None), Phase::Recording, None, String::new(),
            Box::new(|_, _| Some((OFFSCREEN, 1.))), Some(Box::new(|| true)),
        ).unwrap();
        assert!(overlay(|_| ()).is_some());
        dismiss_demo();
        assert!(overlay(|_| ()).is_none());
        present(Phase::Arming, Some(1), |_| Some(OFFSCREEN));
        dismiss_demo();
        assert!(presenting());
        hide(true);
    }

    #[test]
    fn only_the_current_recording_becomes_ready() {
        let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        present(Phase::Arming, Some(2), |_| Some(OFFSCREEN));
        ready(1);
        assert_eq!(overlay(|o| o.phase), Some(Phase::Arming));
        assert!(INPUT.lock().unwrap().is_none());
        ready(2);
        assert_eq!(overlay(|o| o.phase), Some(Phase::Recording));
        INPUT.lock().unwrap().as_mut().unwrap().awake = false;
        levels(&[0.004; 16]);
        assert!(!INPUT.lock().unwrap().as_ref().unwrap().awake);
        levels(&[0.5; 16]);
        assert!(INPUT.lock().unwrap().as_ref().unwrap().awake);
        assert_eq!(INPUT.lock().unwrap().as_ref().unwrap().values, [0.5; 16]);

        present(Phase::Processing, None, |_| Some(OFFSCREEN));
        ready(2);
        assert_eq!(overlay(|o| o.phase), Some(Phase::Processing));
        assert!(INPUT.lock().unwrap().is_none());
        hide(true);
    }
}
