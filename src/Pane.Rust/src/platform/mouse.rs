use crate::{
    clipboard,
    gestures::{
        Gesture, GestureAction, GesturePattern, GestureSettings, GestureTrigger, send_keys,
    },
    platform,
    platform::host::{VolumeActionKind, send_volume_keys},
    super_settings::Settings,
};
use std::{
    ffi::{OsStr, OsString},
    io,
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command},
    ptr,
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_NO_MORE_FILES, HANDLE, HWND, INVALID_HANDLE_VALUE, POINT, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        Threading::{CREATE_NO_WINDOW, CreateEventW, SetEvent, WaitForMultipleObjects},
    },
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, GetKeyboardLayout, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN,
            VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_TAB, VkKeyScanExW,
        },
        Shell::{FOLDERID_Desktop, FOLDERID_System},
        WindowsAndMessaging::{
            GA_ROOT, GetAncestor, GetCursorPos, GetWindowThreadProcessId, WindowFromPoint,
        },
    },
};

#[derive(Clone)]
pub enum Event {
    SuperPanel {
        x: i32,
        y: i32,
        source: platform::selection::SelectionSource,
    },
    GesturePoint {
        x: i32,
        y: i32,
        color: u32,
    },
    GestureHint {
        arrows: String,
        action: Option<String>,
        x: i32,
        y: i32,
    },
    GestureEnd,
    GestureReleased {
        fade_trail: bool,
    },
    GesturePauseRequested,
    GestureActionFailed(String),
}

pub struct MouseHook {
    shutdown: Arc<OwnedHandle>,
    pub control: Control,
    worker: Option<JoinHandle<()>>,
}

#[derive(Clone)]
pub struct Control {
    wake: Arc<OwnedHandle>,
    policy: Arc<Mutex<Policy>>,
}

#[derive(Clone, Eq, PartialEq)]
struct Policy {
    settings: Settings,
    gestures: GestureSettings,
    paused: bool,
    super_module_enabled: bool,
    gestures_module_enabled: bool,
}

impl Policy {
    fn gesture_buttons(&self) -> i32 {
        if self.gestures.enabled && self.gestures_module_enabled {
            i32::from(self.gestures.enabled_buttons)
        } else {
            0
        }
    }
}

impl Control {
    pub fn settings(&self) -> Settings {
        self.policy.lock().unwrap().settings.clone()
    }

    pub fn configure(&self, settings: Settings) -> io::Result<()> {
        self.policy.lock().unwrap().settings = settings;
        self.signal()
    }

    pub fn configure_gestures(&self, gestures: GestureSettings) -> io::Result<()> {
        self.policy.lock().unwrap().gestures = gestures;
        self.signal()
    }

    pub fn set_module_gates(&self, super_enabled: bool, gestures_enabled: bool) -> io::Result<()> {
        {
            let mut policy = self.policy.lock().unwrap();
            policy.super_module_enabled = super_enabled;
            policy.gestures_module_enabled = gestures_enabled;
        }
        self.signal()
    }

    pub fn toggle_pause(&self) -> io::Result<bool> {
        let paused = {
            let mut policy = self.policy.lock().unwrap();
            policy.paused = !policy.paused;
            policy.paused
        };
        self.signal()?;
        Ok(paused)
    }

    fn signal(&self) -> io::Result<()> {
        if unsafe { SetEvent(self.wake.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

impl MouseHook {
    pub fn start() -> clipboard::Result<(Self, async_channel::Receiver<io::Result<Event>>)> {
        let executable = std::env::current_exe()?;
        let root = executable
            .parent()
            .ok_or_else(|| io::Error::other("The Pane executable has no parent directory"))?;
        let data = clipboard::data_directory()?;
        let settings = Settings::read(&data)?;
        let gestures = GestureSettings::read(&data)?;
        Self::start_from(&root.join("Pane.Native.dll"), settings, gestures)
    }

    fn start_from(
        path: &Path,
        settings: Settings,
        gestures: GestureSettings,
    ) -> clipboard::Result<(Self, async_channel::Receiver<io::Result<Event>>)> {
        let native = Native::load(path)?;
        let shutdown = Arc::new(event(true)?);
        let control = Control {
            wake: Arc::new(event(false)?),
            policy: Arc::new(Mutex::new(Policy {
                settings,
                gestures,
                paused: false,
                super_module_enabled: true,
                gestures_module_enabled: true,
            })),
        };
        let (ready, ready_result) = mpsc::sync_channel(0);
        let (sender, receiver) = async_channel::unbounded();
        let signal = shutdown.clone();
        let worker_control = control.clone();
        let worker = thread::Builder::new()
            .name("pane-mouse-router".into())
            .spawn(move || {
                let result = native.run(signal.as_raw_handle(), &worker_control, ready, &sender);
                if let Err(error) = result {
                    let _ = sender.try_send(Err(error));
                }
            })?;
        let hook = Self {
            shutdown,
            control,
            worker: Some(worker),
        };
        ready_result.recv().map_err(io::Error::other)??;
        Ok((hook, receiver))
    }
}

impl Drop for MouseHook {
    fn drop(&mut self) {
        unsafe { SetEvent(self.shutdown.as_raw_handle()) };
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn event(manual_reset: bool) -> io::Result<OwnedHandle> {
    let handle = unsafe { CreateEventW(ptr::null(), i32::from(manual_reset), 0, ptr::null()) };
    if handle.is_null() {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
    }
}

fn competing_process_present(native_result: i32, executable: &OsStr) -> io::Result<bool> {
    if native_result >= 0 {
        return Ok(native_result != 0);
    }

    // The native fast path needs SystemBasicProcessInformation, which is absent
    // on earlier Windows 11 builds. Keep the legacy process-name check there.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    let _snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = unsafe { Process32FirstW(snapshot, &mut entry) };
    while found != 0 {
        let length = entry
            .szExeFile
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(entry.szExeFile.len());
        if OsString::from_wide(&entry.szExeFile[..length]).eq_ignore_ascii_case(executable) {
            return Ok(true);
        }
        found = unsafe { Process32NextW(snapshot, &mut entry) };
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
        Ok(false)
    } else {
        Err(error)
    }
}

#[repr(C)]
#[derive(Default)]
struct NativeEvent {
    kind: i32,
    x: i32,
    y: i32,
    value: i32,
    window: isize,
    pid: u32,
    dpi: u32,
}

struct Session<'a> {
    gesture: Gesture,
    trigger: GestureTrigger,
    target: GestureTarget,
    app_rule: Option<usize>,
    task_switch: Option<TaskSwitch<'a>>,
    volume_step: Option<i32>,
}

#[derive(Clone, Copy)]
struct GestureTarget {
    window: isize,
    pid: u32,
    start: (i32, i32),
}

fn cancel_session(
    session: &mut Option<Session<'_>>,
    events: &async_channel::Sender<io::Result<Event>>,
) {
    if session.take().is_some() {
        let _ = events.try_send(Ok(Event::GestureEnd));
    }
}

struct Native {
    start: unsafe extern "C" fn(i32) -> i32,
    stop: unsafe extern "C" fn(),
    wake: unsafe extern "C" fn(HANDLE),
    poll: unsafe extern "C" fn(*mut NativeEvent) -> i32,
    overflow: unsafe extern "C" fn() -> i32,
    replay: unsafe extern "C" fn(i32, i32, i32, u32) -> i32,
    press_begin: unsafe extern "C" fn(i32, i32, i32, i32, i32, i32, i32),
    press_program: unsafe extern "C" fn(*const u16, *const u16, i32, i32),
    press_gesture_rule: unsafe extern "C" fn(HWND, u32) -> isize,
    press_exclude_process: unsafe extern "C" fn(*const u16, i32),
    press_commit: unsafe extern "C" fn(),
    cancel: unsafe extern "C" fn(),
    policy_dirty: unsafe extern "C" fn() -> i32,
    policy_begin: unsafe extern "C" fn() -> u64,
    policy: unsafe extern "C" fn(isize, u32, i32, i32, i32, i32, i32, i32),
    policy_commit: unsafe extern "C" fn(u64),
    wgestures_present: unsafe extern "C" fn() -> i32,
    begin_input: unsafe extern "C" fn() -> i32,
    end_input: unsafe extern "C" fn(),
    key: unsafe extern "C" fn(u16, i32, i32) -> i32,
    explorer: unsafe extern "C" fn(HWND, *mut u16, i32) -> i32,
    window: unsafe extern "C" fn(HWND, i32) -> i32,
    _library: libloading::Library,
}

const MODIFIER_KEYS: [u16; 8] = [
    VK_LCONTROL,
    VK_RCONTROL,
    VK_LMENU,
    VK_RMENU,
    VK_LSHIFT,
    VK_RSHIFT,
    VK_LWIN,
    VK_RWIN,
];

fn start_volume_adjustment() {
    send_volume_keys(VolumeActionKind::Up, 1);
    send_volume_keys(VolumeActionKind::Down, 1);
}

fn adjust_volume(step: i32, modifier: i32) {
    let (action, count) = match modifier {
        1 => (VolumeActionKind::Up, step),
        2 => (VolumeActionKind::Down, step),
        4 => (VolumeActionKind::Mute, 1),
        _ => return,
    };
    send_volume_keys(action, count);
}

struct InputLease<'a>(&'a Native);

impl Drop for InputLease<'_> {
    fn drop(&mut self) {
        unsafe { (self.0.end_input)() };
    }
}

struct TaskSwitch<'a> {
    lease: InputLease<'a>,
    released: Vec<u16>,
    pressed: Vec<u16>,
    events: &'a async_channel::Sender<io::Result<Event>>,
}

impl TaskSwitch<'_> {
    fn key(&self, key: u16, down: bool) -> io::Result<()> {
        if unsafe { (self.lease.0.key)(key, i32::from(down), 0) } == 0 {
            return Err(io::Error::other("Windows rejected a task switch key"));
        }
        Ok(())
    }

    fn press(&mut self, key: u16) -> io::Result<()> {
        self.key(key, true)?;
        self.pressed.push(key);
        Ok(())
    }

    fn release(&mut self, key: u16) -> io::Result<()> {
        self.key(key, false)?;
        self.pressed.retain(|&pressed| pressed != key);
        Ok(())
    }

    fn step(&mut self, reverse: bool) -> io::Result<()> {
        if reverse {
            self.press(VK_LSHIFT)?;
        }
        self.press(VK_TAB)?;
        self.release(VK_TAB)?;
        if reverse {
            self.release(VK_LSHIFT)?;
        }
        Ok(())
    }
}

impl Drop for TaskSwitch<'_> {
    fn drop(&mut self) {
        for result in self
            .pressed
            .iter()
            .rev()
            .map(|&key| self.key(key, false))
            .chain(self.released.iter().map(|&key| self.key(key, true)))
        {
            if let Err(error) = result {
                let _ = self
                    .events
                    .try_send(Ok(Event::GestureActionFailed(error.to_string())));
            }
        }
    }
}

impl Native {
    fn load(path: &Path) -> clipboard::Result<Self> {
        let library = unsafe { libloading::Library::new(path) }?;
        unsafe {
            Ok(Self {
                start: *library.get(b"PaneStart\0")?,
                stop: *library.get(b"PaneStop\0")?,
                wake: *library.get(b"PaneSetWakeEvent\0")?,
                poll: *library.get(b"PanePoll\0")?,
                overflow: *library.get(b"PaneOverflow\0")?,
                replay: *library.get(b"PaneReplayAt\0")?,
                press_begin: *library.get(b"PanePressPolicyBegin\0")?,
                press_program: *library.get(b"PanePressPolicyProgram\0")?,
                press_gesture_rule: *library.get(b"PanePressPolicyGestureRule\0")?,
                press_exclude_process: *library.get(b"PanePressPolicyExcludeProcess\0")?,
                press_commit: *library.get(b"PanePressPolicyCommit\0")?,
                cancel: *library.get(b"PaneCancelCapture\0")?,
                policy_dirty: *library.get(b"PanePolicyDirty\0")?,
                policy_begin: *library.get(b"PanePolicyBegin\0")?,
                policy: *library.get(b"PanePolicy\0")?,
                policy_commit: *library.get(b"PanePolicyCommit\0")?,
                wgestures_present: *library.get(b"PaneWGesturesPresent\0")?,
                begin_input: *library.get(b"PaneBeginInput\0")?,
                end_input: *library.get(b"PaneEndInput\0")?,
                key: *library.get(b"PaneKey\0")?,
                explorer: *library.get(b"PaneExplorer\0")?,
                window: *library.get(b"PaneWindow\0")?,
                _library: library,
            })
        }
    }

    fn run(
        &self,
        shutdown: HANDLE,
        control: &Control,
        ready: mpsc::SyncSender<io::Result<()>>,
        events: &async_channel::Sender<io::Result<Event>>,
    ) -> io::Result<()> {
        unsafe { (self.wake)(control.wake.as_raw_handle()) };
        let result = self.route(shutdown, control, ready, events);
        unsafe {
            (self.stop)();
            (self.wake)(ptr::null_mut());
        }
        result
    }

    fn route(
        &self,
        shutdown: HANDLE,
        control: &Control,
        ready: mpsc::SyncSender<io::Result<()>>,
        events: &async_channel::Sender<io::Result<Event>>,
    ) -> io::Result<()> {
        // Keep the existing WGestures coexistence check cadence.
        let presence_check_interval = std::time::Duration::from_secs(1);
        let mut running = false;
        let mut next_check = std::time::Instant::now();
        let mut ready = Some(ready);
        let mut session = None;
        let mut policy = control.policy.lock().unwrap().clone();
        let competing = || {
            competing_process_present(
                unsafe { (self.wgestures_present)() },
                OsStr::new("WGestures.exe"),
            )
        };
        loop {
            let now = std::time::Instant::now();
            if now >= next_check {
                next_check = now + presence_check_interval;
                let competing = competing()?;
                let current = control.policy.lock().unwrap().clone();
                let want_running =
                    !competing && (current.super_module_enabled || current.gestures_module_enabled);
                if !want_running && running {
                    unsafe { (self.stop)() };
                    running = false;
                    cancel_session(&mut session, events);
                }
                if want_running && !running {
                    unsafe {
                        policy = current;
                        self.publish_policy(&policy);
                        if (self.start)(0) == 0 {
                            let error = io::Error::other("The native mouse hook could not start");
                            if let Some(ready) = ready.take() {
                                let _ = ready.send(Err(io::Error::other(error.to_string())));
                            }
                            return Err(error);
                        }
                    }
                    running = true;
                }
                if let Some(ready) = ready.take()
                    && ready.send(Ok(())).is_err()
                {
                    return Ok(());
                }
            }
            let wait = next_check
                .saturating_duration_since(std::time::Instant::now())
                .as_millis() as u32;
            let handles = [shutdown, control.wake.as_raw_handle()];
            match unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, wait) } {
                WAIT_OBJECT_0 => return Ok(()),
                WAIT_TIMEOUT => {}
                status if status == WAIT_OBJECT_0 + 1 => {
                    let current = control.policy.lock().unwrap().clone();
                    let want_running =
                        current.super_module_enabled || current.gestures_module_enabled;
                    if !want_running && running {
                        unsafe { (self.stop)() };
                        running = false;
                        cancel_session(&mut session, events);
                        policy = current;
                    } else if want_running && !running {
                        if !competing()? {
                            unsafe {
                                policy = current;
                                self.publish_policy(&policy);
                                if (self.start)(0) != 0 {
                                    running = true;
                                }
                            }
                        }
                    } else if running {
                        if current != policy {
                            policy = current;
                            unsafe {
                                self.publish_policy(&policy);
                                (self.cancel)();
                            }
                            cancel_session(&mut session, events);
                        }
                        self.drain(&mut session, &policy, events);
                    }
                }
                _ => return Err(io::Error::last_os_error()),
            }
        }
    }

    unsafe fn publish_policy(&self, policy: &Policy) {
        let settings = &policy.settings;
        let trigger = if policy.super_module_enabled {
            settings.trigger as i32
        } else {
            0
        };
        unsafe {
            (self.press_begin)(
                policy.gesture_buttons(),
                policy.gestures.stationary_timeout_ms,
                i32::from(policy.gestures.pause_in_fullscreen),
                i32::from(policy.paused),
                trigger,
                settings.hold_ms,
                i32::from(settings.fullscreen),
            );
            for rule in &policy.gestures.app_rules {
                let name: Vec<_> = rule.process_name.encode_utf16().chain([0]).collect();
                let class = rule
                    .window_class
                    .as_ref()
                    .map(|class| class.encode_utf16().chain([0]).collect::<Vec<_>>());
                (self.press_program)(
                    name.as_ptr(),
                    class.as_ref().map_or(ptr::null(), |value| value.as_ptr()),
                    i32::from(rule.disabled),
                    i32::from(!Path::new(&rule.process_name).is_absolute()),
                );
            }
            for program in &settings.excluded_programs {
                let name: Vec<_> = program.trim().encode_utf16().chain([0]).collect();
                (self.press_exclude_process)(name.as_ptr(), 1);
            }
            (self.press_commit)();
        }
    }

    fn gesture_app_rule(
        &self,
        settings: &GestureSettings,
        window: HWND,
        pid: u32,
    ) -> Option<usize> {
        if settings.app_rules.is_empty() {
            return None;
        }
        usize::try_from(unsafe { (self.press_gesture_rule)(window, pid) }).ok()
    }

    fn drain<'a>(
        &'a self,
        session: &mut Option<Session<'a>>,
        policy: &Policy,
        events: &'a async_channel::Sender<io::Result<Event>>,
    ) {
        let paused = policy.paused || !policy.gestures.enabled || !policy.gestures_module_enabled;
        unsafe {
            if (self.policy_dirty)() != 0 {
                let revision = (self.policy_begin)();
                let mut position = POINT::default();
                GetCursorPos(&mut position);
                let window = GetAncestor(WindowFromPoint(position), GA_ROOT);
                let mut pid = 0;
                GetWindowThreadProcessId(window, &mut pid);
                let gesture_buttons = if paused
                    || self
                        .gesture_app_rule(&policy.gestures, window, pid)
                        .is_some_and(|index| policy.gestures.app_rules[index].disabled)
                {
                    0
                } else {
                    policy.gesture_buttons()
                };
                (self.policy)(
                    window as isize,
                    pid,
                    position.x,
                    position.y,
                    96,
                    i32::from(window.is_null() || policy.paused),
                    gesture_buttons,
                    policy.gestures.stationary_timeout_ms,
                );
                (self.policy_commit)(revision);
            }
            let mut event = NativeEvent::default();
            while (self.poll)(&mut event) != 0 {
                if paused && matches!(event.kind, 1..=4) {
                    continue;
                }
                let mut action_to_run = None;
                match event.kind {
                    1 => {
                        let app_rule = self.gesture_app_rule(
                            &policy.gestures,
                            event.window as HWND,
                            event.pid,
                        );
                        if let Some(trigger) = GestureTrigger::from_native(event.value)
                            && policy.gestures.enabled_buttons & trigger as u8 != 0
                            && app_rule
                                .is_none_or(|index| !policy.gestures.app_rules[index].disabled)
                        {
                            *session = Some(Session {
                                gesture: Gesture::new(
                                    event.x,
                                    event.y,
                                    event.dpi,
                                    policy.gestures.allow_diagonal_multi_stroke,
                                ),
                                trigger,
                                target: GestureTarget {
                                    window: event.window,
                                    pid: event.pid,
                                    start: (event.x, event.y),
                                },
                                app_rule,
                                task_switch: None,
                                volume_step: None,
                            });
                            if policy.gestures.show_trail {
                                let _ = events.try_send(Ok(Event::GesturePoint {
                                    x: event.x,
                                    y: event.y,
                                    color: policy.gestures.trail_colors
                                        [(trigger as u8).trailing_zeros() as usize],
                                }));
                            }
                        } else {
                            *session = None;
                            let _ = events.try_send(Ok(Event::GestureEnd));
                        }
                    }
                    2 => {
                        if let Some(session) = session {
                            session.gesture.add(event.x, event.y);
                            if policy.gestures.show_trail {
                                let _ = events.try_send(Ok(Event::GesturePoint {
                                    x: event.x,
                                    y: event.y,
                                    color: policy.gestures.trail_colors
                                        [(session.trigger as u8).trailing_zeros() as usize],
                                }));
                            }
                            if policy.gestures.show_hint
                                && let Some(pattern) = session.gesture.current_pattern()
                            {
                                let matched = policy
                                    .gestures
                                    .resolve(session.trigger, &pattern, session.app_rule)
                                    .map(|b| b.name.clone());
                                let _ = events.try_send(Ok(Event::GestureHint {
                                    arrows: pattern.label(),
                                    action: matched,
                                    x: event.x,
                                    y: event.y,
                                }));
                            }
                        }
                    }
                    3 => {
                        let mut switch_error = None;
                        if let Some(session) = session {
                            if let Some(switch) = &mut session.task_switch {
                                if matches!(event.value, 1 | 2)
                                    && let Err(error) = switch.step(event.value == 1)
                                {
                                    switch_error = Some(error);
                                }
                            } else if let Some(step) = session.volume_step {
                                adjust_volume(step, event.value);
                            } else if let Some(pattern) =
                                session.gesture.modify_pattern(event.value)
                                && let Some(binding) = policy.gestures.resolve_modifier(
                                    session.trigger,
                                    &pattern,
                                    session.app_rule,
                                )
                            {
                                if binding.action == GestureAction::TaskSwitch {
                                    session.gesture.freeze();
                                    match self.begin_task_switch(events) {
                                        Ok(switch) => session.task_switch = Some(switch),
                                        Err(error) => switch_error = Some(error),
                                    }
                                } else if let GestureAction::AdjustVolume { step } = binding.action
                                {
                                    session.gesture.freeze();
                                    session.volume_step = Some(step);
                                    start_volume_adjustment();
                                } else if binding.execute_on_modifier {
                                    session.gesture.freeze();
                                    action_to_run = Some((session.target, binding.action.clone()));
                                }
                            }
                        }
                        if let Some(error) = switch_error {
                            cancel_session(session, events);
                            let _ =
                                events.try_send(Ok(Event::GestureActionFailed(error.to_string())));
                        }
                    }
                    4 => {
                        let _ = events.try_send(Ok(if event.value >= 0 && session.is_some() {
                            Event::GestureReleased {
                                fade_trail: policy.gestures.fade_trail,
                            }
                        } else {
                            Event::GestureEnd
                        }));
                        if let Some(session) = session.take()
                            && event.value >= 0
                            && session.task_switch.is_none()
                            && session.volume_step.is_none()
                            && let Some(pattern) = session.gesture.current_pattern()
                            && let Some(binding) =
                                policy
                                    .gestures
                                    .resolve(session.trigger, &pattern, session.app_rule)
                            && (!binding.execute_on_modifier
                                || matches!(pattern, GesturePattern::Stroke { .. }))
                        {
                            action_to_run = Some((session.target, binding.action.clone()));
                        }
                    }
                    5 => {
                        *session = None;
                        let _ = events.try_send(Ok(Event::GestureEnd));
                        if (self.replay)(event.value, event.x, event.y, event.dpi) == 0 {
                            let _ = events.try_send(Err(io::Error::other(
                                "Windows rejected the mouse click replay",
                            )));
                        }
                    }
                    6 => {
                        *session = None;
                        let _ = events.try_send(Ok(Event::GestureEnd));
                        let proc_name = platform::host::process_name_for_pid(event.pid);
                        if !policy.settings.is_excluded(proc_name.as_deref()) {
                            let _ = events.try_send(Ok(Event::SuperPanel {
                                x: event.x,
                                y: event.y,
                                source: platform::selection::SelectionSource::foreground(),
                            }));
                        }
                    }
                    7 => {
                        *session = None;
                        let _ = events.try_send(Ok(Event::GestureEnd));
                    }
                    _ => {}
                }
                if let Some((target, action)) = action_to_run
                    && let Err(error) =
                        self.execute_action(target, (event.x, event.y), &action, events)
                {
                    let _ = events.try_send(Ok(Event::GestureActionFailed(error.to_string())));
                }
            }
            if (self.overflow)() != 0 {
                *session = None;
                let _ = events.try_send(Ok(Event::GestureEnd));
                let _ = events.try_send(Err(io::Error::other(
                    "The native mouse event queue overflowed",
                )));
            }
        }
    }

    fn execute_action(
        &self,
        target: GestureTarget,
        end: (i32, i32),
        action: &GestureAction,
        events: &async_channel::Sender<io::Result<Event>>,
    ) -> io::Result<()> {
        let hwnd = target.window as HWND;
        match action {
            GestureAction::DoNothing => Ok(()),
            GestureAction::TaskSwitch => self.begin_task_switch(events).map(drop),
            GestureAction::PauseGestures => {
                let _ = events.try_send(Ok(Event::GesturePauseRequested));
                Ok(())
            }
            GestureAction::Hotkey { keys } => self.send_keys(hwnd, target.pid, keys, false),
            GestureAction::KeySequence { steps } => {
                for step in steps {
                    self.send_keys(hwnd, target.pid, step, false)?;
                }
                Ok(())
            }
            GestureAction::SendText { sequence } => self.send_text(hwnd, target.pid, sequence),
            GestureAction::Window { action } => {
                platform::host::perform_window_action(hwnd, *action);
                Ok(())
            }
            GestureAction::SnapWindow { right } => {
                let mut pid = 0;
                if unsafe { GetWindowThreadProcessId(hwnd, &mut pid) } == 0 || pid != target.pid {
                    return Err(io::Error::other("The gesture target has changed"));
                }
                if unsafe { (self.window)(hwnd, if *right { 5 } else { 4 }) } == 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            }
            GestureAction::Volume { action, step } => {
                send_volume_keys(*action, *step);
                Ok(())
            }
            GestureAction::AdjustVolume { .. } => {
                start_volume_adjustment();
                Ok(())
            }
            GestureAction::RunCommand { command, args } => {
                platform::host::open_target(command, args.as_deref(), false)
            }
            GestureAction::CommandScript {
                code,
                working_directory_from_target,
                show_window,
            } => self
                .run_script(
                    target,
                    end,
                    code,
                    *working_directory_from_target,
                    *show_window,
                )
                .map(drop),
            GestureAction::OpenTarget { target } => {
                platform::host::open_target(target, None, false)
            }
            GestureAction::WebSearchSelected { url_template } => {
                if let Ok(Some(text)) =
                    platform::selection::selected_text_with_copy(hwnd as usize, true)
                    && !text.trim().is_empty()
                {
                    let encoded = crate::launcher::state::encode_uri_component(text.trim());
                    let url = url_template.replace("{query}", &encoded);
                    platform::host::open_target(&url, None, false)?;
                }
                Ok(())
            }
        }
    }

    fn begin_task_switch<'a>(
        &'a self,
        events: &'a async_channel::Sender<io::Result<Event>>,
    ) -> io::Result<TaskSwitch<'a>> {
        // Hold the native input transaction until Alt is released, so a concurrent
        // synthetic shortcut cannot pick up the switcher's modifier.
        if unsafe { (self.begin_input)() } == 0 {
            return Err(io::Error::other("The Windows input transaction is busy"));
        }
        let mut switch = TaskSwitch {
            lease: InputLease(self),
            released: Vec::new(),
            pressed: Vec::new(),
            events,
        };
        for key in MODIFIER_KEYS {
            if unsafe { GetAsyncKeyState(i32::from(key)) } < 0 {
                switch.key(key, false)?;
                switch.released.push(key);
            }
        }
        switch.press(VK_LMENU)?;
        switch.step(false)?;
        Ok(switch)
    }

    fn run_script(
        &self,
        target: GestureTarget,
        end: (i32, i32),
        code: &str,
        working_directory_from_target: bool,
        show_window: bool,
    ) -> io::Result<Child> {
        let mut pid = 0;
        if unsafe { GetWindowThreadProcessId(target.window as HWND, &mut pid) } == 0
            || pid != target.pid
        {
            return Err(io::Error::other("The command gesture target has changed"));
        }
        let directory = if working_directory_from_target {
            platform::host::process_path_for_pid(pid).and_then(|path| {
                if path
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("explorer.exe"))
                {
                    // The native Explorer API takes the same Win32 path buffer as the legacy host.
                    let mut path = vec![0; 32768];
                    if unsafe {
                        (self.explorer)(target.window as HWND, path.as_mut_ptr(), path.len() as i32)
                    } != 0
                        && let Some(length) = path.iter().position(|&c| c == 0)
                        && length != 0
                    {
                        return Some(PathBuf::from(OsString::from_wide(&path[..length])));
                    }
                }
                path.parent().map(Path::to_path_buf)
            })
        } else {
            None
        };
        let directory = match directory {
            Some(path) => path,
            None => platform::known_folder(&FOLDERID_Desktop)?,
        };
        let mut command = Command::new(platform::known_folder(&FOLDERID_System)?.join("cmd.exe"));
        // /s removes the outer quotes and leaves quoting inside the imported command intact.
        command.raw_arg(format!(
            "/d /s {} \"{code}\"",
            if show_window { "/k" } else { "/c" }
        ));
        if !show_window {
            command.creation_flags(CREATE_NO_WINDOW);
        }
        command
            .current_dir(directory)
            .env("WG_PROCID", pid.to_string())
            .env("WG_WINID", target.window.to_string())
            .env("WG_STARTPOINT_X", target.start.0.to_string())
            .env("WG_STARTPOINT_Y", target.start.1.to_string())
            .env("WG_ENDPOINT_X", end.0.to_string())
            .env("WG_ENDPOINT_Y", end.1.to_string())
            .spawn()
    }

    fn send_text(&self, target: HWND, process: u32, sequence: &str) -> io::Result<()> {
        let strokes = send_keys::parse(sequence).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "Invalid SendKeys sequence")
        })?;
        let thread = unsafe { GetWindowThreadProcessId(target, ptr::null_mut()) };
        if thread == 0 {
            return Err(io::Error::other("The gesture target has closed"));
        }
        let layout = unsafe { GetKeyboardLayout(thread) };
        for stroke in strokes {
            if let send_keys::Key::Character(character) = stroke.key
                && stroke.modifiers == 0
            {
                let mut units = [0; 2];
                let encoded = character.encode_utf16(&mut units);
                for _ in 0..stroke.repeat {
                    for unit in &*encoded {
                        self.send_keys(target, process, std::slice::from_ref(unit), true)?;
                    }
                }
                continue;
            }
            let (key, modifiers) = match stroke.key {
                send_keys::Key::Virtual(key) => (key, stroke.modifiers),
                send_keys::Key::Character(character) => {
                    let mapped = u16::try_from(u32::from(character))
                        .ok()
                        .map(|unit| unsafe { VkKeyScanExW(unit, layout) })
                        .filter(|&key| key != -1)
                        .ok_or_else(|| {
                            io::Error::other(
                                "The target keyboard layout cannot map this modified character",
                            )
                        })? as u16;
                    (mapped & 0xff, stroke.modifiers | (mapped >> 8) as u8)
                }
            };
            let mut keys = send_keys::modifier_keys(modifiers);
            keys.push(key);
            for _ in 0..stroke.repeat {
                self.send_keys(target, process, &keys, false)?;
            }
        }
        Ok(())
    }

    fn send_keys(&self, target: HWND, process: u32, keys: &[u16], unicode: bool) -> io::Result<()> {
        unsafe {
            let mut pid = 0;
            if platform::foreground() != target
                || GetWindowThreadProcessId(target, &mut pid) == 0
                || pid != process
            {
                return Err(io::Error::other("The gesture target lost focus"));
            }
            if (self.begin_input)() == 0 {
                return Err(io::Error::other("The Windows input transaction is busy"));
            }
            let _lease = InputLease(self);
            if platform::foreground() != target {
                return Err(io::Error::other("The gesture target lost focus"));
            }
            let held: Vec<_> = MODIFIER_KEYS
                .into_iter()
                .filter(|key| GetAsyncKeyState(i32::from(*key)) < 0)
                .collect();
            let mut released = 0;
            let mut pressed = 0;
            let mut succeeded = true;
            for key in &held {
                if (self.key)(*key, 0, 0) == 0 {
                    succeeded = false;
                    break;
                }
                released += 1;
            }
            if succeeded {
                for key in keys {
                    if (self.key)(*key, 1, i32::from(unicode)) == 0 {
                        succeeded = false;
                        break;
                    }
                    pressed += 1;
                }
            }
            for key in keys[..pressed].iter().rev() {
                succeeded &= (self.key)(*key, 0, i32::from(unicode)) != 0;
            }
            for key in &held[..released] {
                succeeded &= (self.key)(*key, 1, 0) != 0;
            }
            if !succeeded {
                return Err(io::Error::other("Windows rejected the gesture shortcut"));
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    #[test]
    fn coexistence_uses_windows_snapshot_when_native_query_is_unavailable() {
        let executable = std::env::current_exe().unwrap();
        let name = executable.file_name().unwrap();
        let absent = format!("{}.exe", uuid::Uuid::new_v4());
        assert!(competing_process_present(-1, name).unwrap());
        assert!(!competing_process_present(-1, OsStr::new(&absent)).unwrap());
        assert!(!competing_process_present(0, name).unwrap());
        assert!(competing_process_present(1, OsStr::new(&absent)).unwrap());
    }

    #[test]
    #[ignore = "requires Pane.Native.dll and an isolated Windows desktop"]
    fn native_mouse_hook_starts_and_releases_on_the_isolated_desktop() {
        type Enter = unsafe extern "C" fn() -> i32;
        type Leave = unsafe extern "C" fn();
        type Active = unsafe extern "C" fn() -> i32;
        let path = std::env::var_os("PANE_TEST_MOUSE_NATIVE").unwrap();
        let path = Path::new(&path);
        unsafe {
            let library = libloading::Library::new(path).unwrap();
            let enter = library.get::<Enter>(b"PaneEnterTestDesktop\0").unwrap();
            let leave = library.get::<Leave>(b"PaneLeaveTestDesktop\0").unwrap();
            let active = library.get::<Active>(b"PaneMouseActive\0").unwrap();
            assert_ne!(enter(), 0);
            struct Desktop(Leave);
            impl Drop for Desktop {
                fn drop(&mut self) {
                    unsafe { (self.0)() };
                }
            }
            let _desktop = Desktop(*leave);
            use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow};
            let null = ptr::null_mut();
            let target = CreateWindowExW(
                0,
                windows_sys::w!("STATIC"),
                ptr::null(),
                0,
                0,
                0,
                1,
                1,
                null,
                null,
                null,
                ptr::null(),
            );
            assert!(!target.is_null());
            let fixture = tempfile::tempdir().unwrap();
            let output = fixture.path().join("gesture result.txt");
            let pid = std::process::id();
            let mut native = Native::load(path).unwrap();
            let command = native.run_script(
                GestureTarget { window: target as isize, pid, start: (-5, 7) },
                (22, 45),
                &format!(
                    r#">"{}" echo %WG_PROCID%,%WG_WINID%,%WG_STARTPOINT_X%,%WG_STARTPOINT_Y%,%WG_ENDPOINT_X%,%WG_ENDPOINT_Y%"#,
                    output.display(),
                ),
                false,
                false,
            );
            use windows_sys::Win32::Graphics::Gdi::{
                GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
            };
            use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;
            let monitor = MonitorFromWindow(target, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            assert_ne!(GetMonitorInfoW(monitor, &mut info), 0);
            let (fixture_events, fixture_incoming) = async_channel::unbounded();
            let gesture_target = GestureTarget {
                window: target as isize,
                pid,
                start: (0, 0),
            };
            native
                .execute_action(
                    gesture_target,
                    (0, 0),
                    &GestureAction::SnapWindow { right: true },
                    &fixture_events,
                )
                .unwrap();
            let mut rect = Default::default();
            assert_ne!(GetWindowRect(target, &mut rect), 0);
            let half_width = (info.rcWork.right - info.rcWork.left) / 2;
            assert_eq!(rect.left, info.rcWork.left + half_width);
            assert_eq!(rect.right - rect.left, half_width);
            native
                .execute_action(
                    gesture_target,
                    (0, 0),
                    &GestureAction::PauseGestures,
                    &fixture_events,
                )
                .unwrap();
            assert!(matches!(
                fixture_incoming.try_recv().unwrap().unwrap(),
                Event::GesturePauseRequested
            ));
            DestroyWindow(target);
            assert!(command.unwrap().wait().unwrap().success());
            assert_eq!(
                std::fs::read_to_string(output).unwrap().trim(),
                format!("{pid},{},-5,7,22,45", target as isize),
            );
            for _ in 0..2 {
                let (hook, _) =
                    MouseHook::start_from(path, Settings::default(), GestureSettings::default())
                        .unwrap();
                assert_ne!(active(), 0);
                drop(hook);
                assert_eq!(active(), 0);
            }

            static BEGIN: AtomicBool = AtomicBool::new(false);
            static COMPETING: AtomicBool = AtomicBool::new(false);
            static SWITCH_KEYS: Mutex<Vec<(u16, bool)>> = Mutex::new(Vec::new());
            static REJECT_TAB_AT: AtomicUsize = AtomicUsize::new(0);
            static SWITCH_EVENTS: Mutex<std::collections::VecDeque<NativeEvent>> =
                Mutex::new(std::collections::VecDeque::new());
            unsafe extern "C" fn record_key(key: u16, down: i32, _: i32) -> i32 {
                if key == VK_TAB
                    && down != 0
                    && matches!(
                        REJECT_TAB_AT
                            .try_update(Ordering::SeqCst, Ordering::SeqCst, |remaining| remaining
                                .checked_sub(1)),
                        Ok(1)
                    )
                {
                    return 0;
                }
                SWITCH_KEYS.lock().unwrap().push((key, down != 0));
                1
            }
            unsafe extern "C" fn poll(output: *mut NativeEvent) -> i32 {
                if let Some(event) = SWITCH_EVENTS.lock().unwrap().pop_front() {
                    unsafe { output.write(event) };
                    return 1;
                }
                if !BEGIN.swap(false, Ordering::SeqCst) {
                    return 0;
                }
                unsafe {
                    output.write(NativeEvent {
                        kind: 1,
                        value: 1,
                        dpi: 96,
                        ..Default::default()
                    });
                }
                1
            }
            unsafe extern "C" fn competitor() -> i32 {
                i32::from(COMPETING.load(Ordering::SeqCst))
            }

            let send_key = native.key;
            native.key = record_key;
            let (switch_events, _) = async_channel::unbounded();
            {
                let mut switch = native.begin_task_switch(&switch_events).unwrap();
                switch.step(true).unwrap();
            }
            let expected = [
                (VK_LMENU, true),
                (VK_TAB, true),
                (VK_TAB, false),
                (VK_LSHIFT, true),
                (VK_TAB, true),
                (VK_TAB, false),
                (VK_LSHIFT, false),
                (VK_LMENU, false),
            ];
            assert!(
                SWITCH_KEYS
                    .lock()
                    .unwrap()
                    .windows(expected.len())
                    .any(|keys| keys == expected)
            );
            native.poll = poll;
            SWITCH_KEYS.lock().unwrap().clear();
            SWITCH_EVENTS.lock().unwrap().extend(
                [
                    (1, 1, 0),
                    (2, 0, -64),
                    (3, 2, -64),
                    (3, 1, -64),
                    (4, 0, -64),
                ]
                .map(|(kind, value, x)| NativeEvent {
                    kind,
                    value,
                    x,
                    dpi: 96,
                    ..Default::default()
                }),
            );
            let mut gestures = GestureSettings::default();
            gestures.bindings[0].action = GestureAction::TaskSwitch;
            let mut switch_policy = Policy {
                settings: Settings::default(),
                gestures,
                paused: false,
                super_module_enabled: true,
                gestures_module_enabled: true,
            };
            let mut switch_session = None;
            native.drain(&mut switch_session, &switch_policy, &switch_events);
            assert!(switch_session.is_none());
            drop(switch_session);
            assert!(
                SWITCH_KEYS
                    .lock()
                    .unwrap()
                    .windows(expected.len())
                    .any(|keys| keys == expected)
            );
            for button in [
                crate::gestures::ModifierButton::WheelDown,
                crate::gestures::ModifierButton::WheelUp,
            ] {
                let mut exact = switch_policy.gestures.bindings[0].clone();
                exact.pattern = GesturePattern::Modified {
                    directions: vec![crate::gestures::Direction::Left],
                    button,
                };
                // Explicit rules used to retry on release when the switcher failed.
                exact.execute_on_modifier = false;
                switch_policy.gestures.bindings.push(exact);
            }
            for fail_at in [1, 2] {
                SWITCH_KEYS.lock().unwrap().clear();
                REJECT_TAB_AT.store(fail_at, Ordering::SeqCst);
                SWITCH_EVENTS.lock().unwrap().extend(
                    [
                        (1, 1, 0),
                        (2, 0, -64),
                        (3, 2, -64),
                        (3, 1, -64),
                        (4, 0, -64),
                    ]
                    .map(|(kind, value, x)| NativeEvent {
                        kind,
                        value,
                        x,
                        dpi: 96,
                        ..Default::default()
                    }),
                );
                let (failed_events, incoming) = async_channel::unbounded();
                let mut failed_session = None;
                native.drain(&mut failed_session, &switch_policy, &failed_events);
                assert!(failed_session.is_none());
                let keys = SWITCH_KEYS.lock().unwrap();
                let cleanup: &[(u16, bool)] = if fail_at == 1 {
                    &[(VK_LMENU, true), (VK_LMENU, false)]
                } else {
                    &[(VK_LSHIFT, true), (VK_LSHIFT, false), (VK_LMENU, false)]
                };
                assert!(keys.windows(cleanup.len()).any(|window| window == cleanup));
                assert_eq!(
                    keys.iter().filter(|&&key| key == (VK_TAB, true)).count(),
                    fail_at - 1
                );
                let reported: Vec<_> = std::iter::from_fn(|| incoming.try_recv().ok())
                    .filter(|event| {
                        matches!(
                            event,
                            Ok(Event::GestureEnd | Event::GestureActionFailed(_)) | Err(_)
                        )
                    })
                    .collect();
                assert!(matches!(
                    reported.as_slice(),
                    [Ok(Event::GestureEnd), Ok(Event::GestureActionFailed(message)), Ok(Event::GestureEnd)]
                        if !message.is_empty()
                ));
            }
            native.key = send_key;
            native.wgestures_present = competitor;
            let control = Control {
                wake: Arc::new(event(false).unwrap()),
                policy: Arc::new(Mutex::new(Policy {
                    settings: Settings::default(),
                    gestures: GestureSettings::default(),
                    paused: false,
                    super_module_enabled: true,
                    gestures_module_enabled: true,
                })),
            };
            let shutdown = Arc::new(event(true).unwrap());
            let stop = shutdown.clone();
            let worker_control = control.clone();
            let (ready, started) = mpsc::sync_channel(0);
            let (events, incoming) = async_channel::unbounded();
            let worker = thread::spawn(move || {
                native
                    .run(stop.as_raw_handle(), &worker_control, ready, &events)
                    .unwrap();
            });
            let hook = MouseHook {
                shutdown,
                control,
                worker: Some(worker),
            };
            started.recv().unwrap().unwrap();
            let receive = || {
                // Allow the router to observe its existing one-second process-check cadence.
                let deadline = Instant::now() + Duration::from_secs(3);
                loop {
                    if let Ok(event) = incoming.try_recv() {
                        return event.unwrap();
                    }
                    assert!(Instant::now() < deadline, "expected a mouse router event");
                    thread::sleep(Duration::from_millis(10));
                }
            };
            for pause in [true, false] {
                BEGIN.store(true, Ordering::SeqCst);
                hook.control.signal().unwrap();
                assert!(matches!(receive(), Event::GesturePoint { .. }));
                if pause {
                    assert!(hook.control.toggle_pause().unwrap());
                } else {
                    COMPETING.store(true, Ordering::SeqCst);
                }
                assert!(matches!(receive(), Event::GestureEnd));
                if pause {
                    assert!(!hook.control.toggle_pause().unwrap());
                }
            }
            assert_eq!(active(), 0);
            drop(hook);
        }
    }
}
