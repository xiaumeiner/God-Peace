use std::{
    cell::Cell,
    mem, ptr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

#[cfg(debug_assertions)]
use std::sync::atomic::AtomicU32;

use windows_sys::Win32::{
    Foundation::{GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
    Graphics::Gdi::{GetDC, ReleaseDC, AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::Dialogs::{
            CommDlgExtendedError, GetSaveFileNameW, OFN_DONTADDTORECENT, OFN_NOCHANGEDIR,
            OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
        },
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE,
            TRACKMOUSEEVENT, VK_END, VK_F10, VK_F2, VK_F3,
        },
        WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetSystemMetrics,
            GetWindowDisplayAffinity, GetWindowLongPtrW, GetWindowRect, LoadCursorW, PeekMessageW,
            PostQuitMessage, RegisterClassExW, SetCursor, SetLayeredWindowAttributes,
            SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow,
            TranslateMessage, UpdateLayeredWindow, CREATESTRUCTW, GWLP_USERDATA, HTCLIENT,
            HTTRANSPARENT, HWND_TOPMOST, IDC_ARROW, LWA_ALPHA, MSG, PM_REMOVE, SM_CXSCREEN,
            SM_CYSCREEN, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA,
            WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_CAPTURECHANGED, WM_DESTROY, WM_LBUTTONDOWN,
            WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCREATE, WM_NCDESTROY, WM_NCHITTEST, WM_QUIT,
            WM_SETCURSOR, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
            WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
        },
    },
};

use crate::{
    aim::{self, AimEngine, CursorMotion},
    canvas::Canvas,
    composition::CompositionRenderer,
    config::Config,
    display::secondary_client_area,
    game::Snapshot,
    process::{foreground_pid, GameWindow},
    ui::{self, Latest, MenuState, StatusNotice, Viewport},
};

pub struct Overlay {
    hwnd: HWND,
    input_hwnd: HWND,
    canvas: Canvas,
    snapshot: Arc<Latest<Snapshot>>,
    config: Arc<Latest<Config>>,
    connected_pid: Arc<std::sync::Mutex<Option<u32>>>,
    shutdown: Arc<AtomicBool>,
    interactive: bool,
    input_state: Arc<InputState>,
    capture_error: Option<String>,
    input_error: Option<String>,
    notice: Option<StatusNotice>,
    use_composition: bool,
    composition: Option<CompositionRenderer>,
    aim_engine: AimEngine,
    cursor: CursorMotion,
    aim_toggled: bool,
    #[cfg(debug_assertions)]
    target_required: bool,
}

impl Overlay {
    pub fn new(
        snapshot: Arc<Latest<Snapshot>>,
        config: Arc<Latest<Config>>,
        connected_pid: Arc<std::sync::Mutex<Option<u32>>>,
        shutdown: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        unsafe {
            let instance = GetModuleHandleW(ptr::null());
            if instance.is_null() {
                return Err("GetModuleHandleW failed".into());
            }
            let arrow = LoadCursorW(ptr::null_mut(), IDC_ARROW);
            if arrow.is_null() {
                return Err(format!("LoadCursorW: {}", GetLastError()));
            }
            let class_name = wide("GodplaysNativeWindow");
            let window_name = wide("Godplays");
            let wnd_class = WNDCLASSEXW {
                cbSize: mem::size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: Some(window_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: instance,
                hIcon: ptr::null_mut(),
                hCursor: arrow,
                hbrBackground: ptr::null_mut(),
                lpszMenuName: ptr::null(),
                lpszClassName: class_name.as_ptr(),
                hIconSm: ptr::null_mut(),
            };
            if RegisterClassExW(&wnd_class) == 0 {
                return Err(format!("RegisterClassExW: {}", GetLastError()));
            }
            let input_state = Arc::new(InputState::new(config.clone(), shutdown.clone()));
            let input_class_name = wide("GodplaysNativeInput");
            let input_class = WNDCLASSEXW {
                cbSize: mem::size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: Some(input_window_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: instance,
                hIcon: ptr::null_mut(),
                hCursor: arrow,
                hbrBackground: ptr::null_mut(),
                lpszMenuName: ptr::null(),
                lpszClassName: input_class_name.as_ptr(),
                hIconSm: ptr::null_mut(),
            };
            if RegisterClassExW(&input_class) == 0 {
                return Err(format!("RegisterClassExW(menu): {}", GetLastError()));
            }
            let width = GetSystemMetrics(SM_CXSCREEN);
            let height = GetSystemMetrics(SM_CYSCREEN);
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE,
                class_name.as_ptr(),
                window_name.as_ptr(),
                WS_POPUP,
                0,
                0,
                width,
                height,
                ptr::null_mut(),
                ptr::null_mut(),
                instance,
                ptr::null(),
            );
            if hwnd.is_null() {
                return Err(format!("CreateWindowExW: {}", GetLastError()));
            }
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let canvas = match Canvas::new(width, height) {
                Ok(canvas) => canvas,
                Err(error) => {
                    DestroyWindow(hwnd);
                    return Err(error);
                }
            };
            // This separate transparent window receives clicks only while the
            // menu is open; the drawing surface always stays click-through.
            let input_hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                input_class_name.as_ptr(),
                window_name.as_ptr(),
                WS_POPUP,
                0,
                0,
                width,
                height,
                ptr::null_mut(),
                ptr::null_mut(),
                instance,
                Arc::into_raw(input_state.clone()) as *mut std::ffi::c_void,
            );
            if input_hwnd.is_null() {
                DestroyWindow(hwnd);
                return Err(format!("CreateWindowExW(menu): {}", GetLastError()));
            }
            if SetLayeredWindowAttributes(input_hwnd, 0, 1, LWA_ALPHA) == 0 {
                let error = GetLastError();
                DestroyWindow(input_hwnd);
                DestroyWindow(hwnd);
                return Err(format!("SetLayeredWindowAttributes: {error}"));
            }
            Ok(Self {
                hwnd,
                input_hwnd,
                canvas,
                snapshot,
                config,
                connected_pid,
                shutdown,
                interactive: true,
                input_state,
                capture_error: None,
                input_error: None,
                notice: None,
                use_composition: false,
                composition: None,
                aim_engine: AimEngine::default(),
                cursor: CursorMotion::default(),
                aim_toggled: false,
                #[cfg(debug_assertions)]
                target_required: false,
            })
        }
    }

    pub fn composition(mut self) -> Self {
        self.use_composition = true;
        self
    }

    #[cfg(debug_assertions)]
    pub fn diagnostic_controls(self) -> Self {
        self.input_state
            .diagnostic_controls
            .store(1, Ordering::Release);
        self
    }

    #[cfg(debug_assertions)]
    pub fn desktop_for_check(mut self) -> Self {
        self.target_required = false;
        self
    }

    #[cfg(debug_assertions)]
    pub fn use_layered_for_check(mut self) -> Self {
        self.use_composition = false;
        self
    }

    fn recreate_drawing_window(&mut self, composition: bool) -> Result<(), String> {
        let previous = self.hwnd;
        let (width, height) =
            unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
        let styles = WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let styles = if composition {
            styles | WS_EX_NOREDIRECTIONBITMAP
        } else {
            styles | WS_EX_LAYERED
        };
        let hwnd = unsafe {
            CreateWindowExW(
                styles,
                wide("GodplaysNativeWindow").as_ptr(),
                wide("Godplays").as_ptr(),
                WS_POPUP,
                0,
                0,
                width,
                height,
                ptr::null_mut(),
                ptr::null_mut(),
                GetModuleHandleW(ptr::null()),
                ptr::null(),
            )
        };
        if hwnd.is_null() {
            return Err(format!("CreateWindowExW(composition): {}", unsafe {
                GetLastError()
            }));
        }
        unsafe {
            // Replacing only the drawing surface is not application shutdown.
            // DestroyWindow dispatches WM_DESTROY synchronously on this thread.
            RECREATING_DRAWING.with(|recreating| recreating.set(true));
            DestroyWindow(previous);
            RECREATING_DRAWING.with(|recreating| recreating.set(false));
            self.hwnd = hwnd;
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        Ok(())
    }

    pub fn run(mut self) -> Result<(), String> {
        let mut last_frame = Instant::now() - Duration::from_secs(1);
        let mut last_poll = Instant::now() - Duration::from_secs(1);
        let mut affinity = None;
        let mut previous_keys = [false; 256];
        let mut width = 0;
        let mut height = 0;
        let mut game_window: Option<GameWindow> = None;
        unsafe {
            if self.use_composition {
                self.recreate_drawing_window(true)?;
                match CompositionRenderer::new(self.hwnd) {
                    Ok(renderer) => {
                        self.composition = Some(renderer);
                        self.notice =
                            Some(StatusNotice::info("Экспериментальный composition-рендер"));
                    }
                    Err(error) => {
                        self.recreate_drawing_window(false)?;
                        self.notice = Some(StatusNotice::info(format!(
                            "Composition недоступен; обычный режим: {error}"
                        )));
                    }
                }
            }
            while !self.shutdown.load(Ordering::Acquire) {
                let mut message: MSG = mem::zeroed();
                while PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    if message.message == WM_QUIT {
                        self.shutdown.store(true, Ordering::Release);
                        break;
                    }
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
                if self.shutdown.load(Ordering::Acquire) {
                    break;
                }
                self.poll_hotkeys(&mut previous_keys);
                if self.shutdown.load(Ordering::Acquire) {
                    break;
                }
                let now = Instant::now();
                let config = self.current_config();
                let viewport = Viewport {
                    width: width.max(1) as f32,
                    height: height.max(1) as f32,
                };
                let aim_active = if config.aim_toggle {
                    self.aim_toggled
                } else {
                    GetAsyncKeyState(config.aim_hold_key as i32) < 0
                };
                let foreground = foreground_pid();
                let connected = *self
                    .connected_pid
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let game_foreground = connected.is_some() && connected == foreground;
                let aim_enabled = config.aim_enabled
                    && aim_active
                    && game_foreground
                    && !config.clean_view
                    && !config.show_menu;
                let (aim_target, aim_delta) = {
                    let snapshot = self.snapshot.get();
                    let candidates = snapshot.as_deref().and_then(|s| {
                        if let Snapshot::Frame(frame) = s {
                            Some(aim::candidates(frame, &config, viewport))
                        } else {
                            None
                        }
                    });
                    let candidates = candidates.unwrap_or_default();
                    let step =
                        self.aim_engine
                            .update(&config, &candidates, viewport, aim_enabled, now);
                    if step.suppress_motion_once {
                        self.cursor.reset();
                    }
                    (step.target, step.delta)
                };
                if aim_enabled {
                    match self.cursor.apply(aim_delta) {
                        Ok(()) => self.input_error = None,
                        Err(code) => {
                            let error = format!("Ввод aim отклонён Windows: {code}");
                            if self.input_error.as_deref() != Some(error.as_str()) {
                                crate::diagnostic(
                                    crate::diagnostic_path().as_deref(),
                                    &format!("aim SendInput: Win32 error {code}"),
                                );
                            }
                            self.input_error = Some(error);
                        }
                    }
                } else {
                    self.cursor.reset();
                    self.input_error = None;
                }
                if last_poll.elapsed() >= Duration::from_millis(50) {
                    last_poll = Instant::now();
                    let config = self.current_config();
                    let pid = *self
                        .connected_pid
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    let target = pid.and_then(|pid| {
                        if game_window
                            .as_ref()
                            .is_some_and(|window| window.process_id() != pid)
                        {
                            game_window = None;
                        }
                        game_window
                            .get_or_insert_with(|| GameWindow::new(pid))
                            .client_area()
                    });
                    if affinity != Some(config.exclude_from_capture) {
                        affinity = Some(config.exclude_from_capture);
                        self.apply_capture_affinity(config.exclude_from_capture);
                    }
                    let next_rect = match (pid, target) {
                        (Some(_), Some(area)) => {
                            Some((area.left, area.top, area.width, area.height))
                        }
                        (Some(_), None) => None,
                        (None, _) => self.missing_target_rect(),
                    };
                    let next_rect = match (config.secondary_display, next_rect) {
                        (true, Some(baseline)) => {
                            let (_, _, width, height) = baseline;
                            match secondary_client_area(baseline) {
                                Some(display) => Some((
                                    display.left + (display.right - display.left - width) / 2,
                                    display.top + (display.bottom - display.top - height) / 2,
                                    width,
                                    height,
                                )),
                                None => Some(baseline),
                            }
                        }
                        (_, area) => area,
                    };
                    if config.clean_view {
                        self.stop_mouse_capture();
                        ShowWindow(self.input_hwnd, SW_HIDE);
                        ShowWindow(self.hwnd, SW_HIDE);
                    } else {
                        match next_rect {
                            Some((x, y, next_width, next_height))
                                if next_width > 0
                                    && next_height > 0
                                    && next_width <= 16384
                                    && next_height <= 16384 =>
                            {
                                let interactive = self.interactive && config.show_menu;
                                if next_width != width || next_height != height {
                                    self.canvas = Canvas::new(next_width, next_height)?;
                                    width = next_width;
                                    height = next_height;
                                    self.input_state.set_viewport(ui::Viewport {
                                        width: width as f32,
                                        height: height as f32,
                                    });
                                    last_frame = Instant::now() - Duration::from_secs(1);
                                }
                                ShowWindow(
                                    self.input_hwnd,
                                    if interactive {
                                        SW_SHOWNOACTIVATE
                                    } else {
                                        SW_HIDE
                                    },
                                );
                                if interactive {
                                    SetWindowPos(
                                        self.input_hwnd,
                                        HWND_TOPMOST,
                                        x,
                                        y,
                                        next_width,
                                        next_height,
                                        SWP_NOACTIVATE,
                                    );
                                } else {
                                    self.stop_mouse_capture();
                                }
                                SetWindowPos(
                                    self.hwnd,
                                    HWND_TOPMOST,
                                    x,
                                    y,
                                    next_width,
                                    next_height,
                                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                                );
                            }
                            _ => {
                                self.stop_mouse_capture();
                                ShowWindow(self.input_hwnd, SW_HIDE);
                                ShowWindow(self.hwnd, SW_HIDE);
                            }
                        }
                    }
                }
                if width == 0 {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                }
                if self.current_config().clean_view {
                    thread::sleep(Duration::from_millis(4));
                    continue;
                }
                let config = self.current_config();
                let input_notice = self.input_state.notice();
                let snapshot = self
                    .snapshot
                    .get()
                    .unwrap_or_else(|| Arc::new(Snapshot::Searching("Поиск GTA V".into())));
                let frame_time = Duration::from_secs_f64(1.0 / config.target_hz as f64);
                if last_frame.elapsed() >= frame_time {
                    self.canvas.clear();
                    ui::draw(
                        &mut self.canvas,
                        &snapshot,
                        &config,
                        self.input_state.menu_state(),
                        aim_target,
                        self.capture_error
                            .as_deref()
                            .map(StatusNotice::error)
                            .or_else(|| self.input_error.as_deref().map(StatusNotice::error))
                            .or_else(|| self.notice.clone())
                            .or(input_notice),
                        Viewport {
                            width: width as f32,
                            height: height as f32,
                        },
                    );
                    if let Some(renderer) = &mut self.composition {
                        if let Err(error) = renderer.present(self.hwnd, &self.canvas) {
                            self.composition = None;
                            self.recreate_drawing_window(false)?;
                            self.notice = Some(StatusNotice::info(format!(
                                "Composition потерян; обычный режим: {error}"
                            )));
                        }
                    }
                    if self.composition.is_none() {
                        present(self.hwnd, &self.canvas)?;
                    }
                    last_frame = Instant::now();
                }
                let remaining = frame_time.saturating_sub(last_frame.elapsed());
                thread::sleep(
                    remaining
                        .min(Duration::from_millis(4))
                        .max(Duration::from_millis(1)),
                );
            }
            self.stop_mouse_capture();
            DestroyWindow(self.input_hwnd);
            DestroyWindow(self.hwnd);
        }
        Ok(())
    }

    fn missing_target_rect(&self) -> Option<(i32, i32, i32, i32)> {
        #[cfg(debug_assertions)]
        if self.target_required {
            return None;
        }
        Some((0, 0, unsafe { GetSystemMetrics(SM_CXSCREEN) }, unsafe {
            GetSystemMetrics(SM_CYSCREEN)
        }))
    }

    #[cfg(debug_assertions)]
    pub fn require_target(mut self) -> Self {
        self.target_required = true;
        self.interactive = true;
        self
    }

    fn stop_mouse_capture(&mut self) {
        SLIDER_ACTIVE.with(|active| active.set(ui::Hit::None));
        // Do not leave a captured mouse button on a hidden window.
        unsafe { ReleaseCapture() };
    }

    fn poll_hotkeys(&mut self, previous: &mut [bool; 256]) {
        #[cfg(debug_assertions)]
        if self.input_state.diagnostic_controls.load(Ordering::Acquire) != 0 {
            return;
        }
        let mut menu = self.input_state.menu_state();
        let binding = menu.binding;
        if binding != ui::BindTarget::None {
            self.stop_mouse_capture();
            let down: [bool; 256] = std::array::from_fn(|key| {
                (1..=0xFE).contains(&key) && unsafe { GetAsyncKeyState(key as i32) } < 0
            });
            let edges: Vec<u32> = (1..=0xFE)
                .filter(|key| down[*key] && !previous[*key])
                .map(|key| key as u32)
                .collect();
            let action = binding_decision(
                binding,
                &mut menu.binding_block,
                self.current_config().menu_key,
                &down,
                &edges,
            );
            // A key accepted in this poll cannot leave a stale edge for toggle Aim.
            previous.copy_from_slice(&down);
            match action {
                BindingAction::Wait => self.input_state.set_menu_state(menu),
                BindingAction::Cancel => {
                    menu.binding = ui::BindTarget::None;
                    menu.binding_block = None;
                    self.input_state.set_menu_state(menu);
                    self.notice = Some("Назначение клавиши отменено".into());
                }
                BindingAction::Assign(key) => {
                    let mut config = self.current_config();
                    match binding {
                        ui::BindTarget::Menu => {
                            config.menu_key = key;
                            self.notice = Some(StatusNotice::info(format!(
                                "Клавиша меню: {} (F10 — сохранить)",
                                ui::key_name(key)
                            )));
                        }
                        ui::BindTarget::Aim => {
                            config.aim_hold_key = key;
                            self.notice = Some(StatusNotice::info(format!(
                                "Клавиша aim: {} (F10 — сохранить)",
                                ui::key_name(key)
                            )));
                        }
                        ui::BindTarget::None => {}
                    }
                    config.validate();
                    self.config.set(config);
                    menu.binding = ui::BindTarget::None;
                    menu.binding_block = None;
                    self.input_state.set_menu_state(menu);
                }
                BindingAction::Rejected(key) => {
                    self.notice = Some(StatusNotice::info(format!(
                        "{} зарезервирована для управления",
                        ui::key_name(key)
                    )));
                }
            }
            return;
        }
        if pressed(VK_END as i32, previous) {
            self.shutdown.store(true, Ordering::Release);
            return;
        }
        if pressed(self.current_config().menu_key as i32, previous) {
            let mut config = self.current_config();
            let show_menu = !config.show_menu;
            config.show_menu = show_menu;
            self.interactive = show_menu;
            self.config.set(config);
            if !show_menu {
                self.stop_mouse_capture();
            }
        }
        if pressed(VK_F2 as i32, previous) {
            let mut config = self.current_config();
            config.enabled = !config.enabled;
            self.config.set(config);
        }
        if pressed(VK_F3 as i32, previous) {
            let mut config = self.current_config();
            config.clean_view = !config.clean_view;
            self.config.set(config);
        }
        if pressed(self.current_config().aim_hold_key as i32, previous)
            && self.current_config().aim_toggle
        {
            self.aim_toggled = !self.aim_toggled;
        }
        if pressed(VK_F10 as i32, previous) {
            if let Some(config) = self.config.get() {
                self.notice = Some(match config.save() {
                    Ok(()) => StatusNotice::info("Настройки сохранены"),
                    Err(error) => StatusNotice::error(format!("Ошибка сохранения: {error}")),
                });
            }
        }
    }

    fn apply_capture_affinity(&mut self, enabled: bool) {
        let affinity = if enabled {
            WDA_EXCLUDEFROMCAPTURE
        } else {
            WDA_NONE
        };
        let mut actual = [0; 2];
        unsafe {
            let drawing = SetWindowDisplayAffinity(self.hwnd, affinity);
            let drawing_error = GetLastError();
            let input = SetWindowDisplayAffinity(self.input_hwnd, affinity);
            let input_error = GetLastError();
            self.capture_error = if drawing == 0 || input == 0 {
                Some(format!(
                    "Скрытие в записи недоступно: Win32 {drawing_error}/{input_error}"
                ))
            } else if GetWindowDisplayAffinity(self.hwnd, &mut actual[0]) == 0
                || GetWindowDisplayAffinity(self.input_hwnd, &mut actual[1]) == 0
            {
                Some(format!("Проверка режима записи: {}", GetLastError()))
            } else if actual != [affinity, affinity] {
                Some("Windows не применила скрытие к обоим окнам".into())
            } else {
                None
            };
            crate::diagnostic(
                crate::diagnostic_path().as_deref(),
                &format!(
                    "capture affinity: requested=0x{affinity:X}, drawing=0x{:X}, input=0x{:X}",
                    actual[0], actual[1]
                ),
            );
        }
    }

    fn current_config(&self) -> Config {
        (*self
            .config
            .get()
            .unwrap_or_else(|| Arc::new(Config::default())))
        .clone()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BindingAction {
    Wait,
    Cancel,
    Assign(u32),
    Rejected(u32),
}

fn binding_decision(
    target: ui::BindTarget,
    blocked: &mut Option<u32>,
    menu_key: u32,
    down: &[bool; 256],
    edges: &[u32],
) -> BindingAction {
    if let Some(key) = *blocked {
        if down[key as usize] {
            return BindingAction::Wait;
        }
        *blocked = None;
    }
    if edges.contains(&0x1B) {
        return BindingAction::Cancel;
    }
    if let Some(&key) = edges.first() {
        let valid = match target {
            ui::BindTarget::Menu => crate::config::valid_menu_key(key),
            ui::BindTarget::Aim => crate::config::valid_aim_key(key, menu_key),
            ui::BindTarget::None => false,
        };
        return if valid {
            BindingAction::Assign(key)
        } else {
            BindingAction::Rejected(key)
        };
    }
    BindingAction::Wait
}

fn pressed(key: i32, previous: &mut [bool; 256]) -> bool {
    let down = unsafe { GetAsyncKeyState(key) } < 0;
    let was_down = mem::replace(&mut previous[key as usize], down);
    down && !was_down
}

pub unsafe fn present(hwnd: HWND, canvas: &Canvas) -> Result<(), String> {
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let mut rect: RECT = mem::zeroed();
    if GetWindowRect(hwnd, &mut rect) == 0 {
        return Err(format!("GetWindowRect: {}", GetLastError()));
    }
    let destination = POINT {
        x: rect.left,
        y: rect.top,
    };
    let size = SIZE {
        cx: canvas.width,
        cy: canvas.height,
    };
    let source = POINT { x: 0, y: 0 };
    let screen = GetDC(ptr::null_mut());
    let result = UpdateLayeredWindow(
        hwnd,
        screen,
        &destination,
        &size,
        canvas.dc(),
        &source,
        0,
        &blend,
        ULW_ALPHA,
    );
    if !screen.is_null() {
        ReleaseDC(ptr::null_mut(), screen);
    }
    if result == 0 {
        return Err(format!("UpdateLayeredWindow: {}", GetLastError()));
    }
    Ok(())
}

struct InputState {
    config: Arc<Latest<Config>>,
    shutdown: Arc<AtomicBool>,
    menu_state: Mutex<MenuState>,
    #[cfg(debug_assertions)]
    diagnostic_controls: AtomicU32,
    notice: Mutex<Option<StatusNotice>>,
    viewport: Mutex<Viewport>,
}

impl InputState {
    fn new(config: Arc<Latest<Config>>, shutdown: Arc<AtomicBool>) -> Self {
        let viewport = Viewport {
            width: unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(1) as f32,
            height: unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(1) as f32,
        };
        Self {
            config,
            shutdown,
            menu_state: Mutex::new(MenuState::default()),
            #[cfg(debug_assertions)]
            diagnostic_controls: AtomicU32::new(0),
            notice: Mutex::new(None),
            viewport: Mutex::new(viewport),
        }
    }

    fn menu_state(&self) -> MenuState {
        *self
            .menu_state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn set_menu_state(&self, state: MenuState) {
        *self
            .menu_state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = state;
    }

    fn viewport(&self) -> Viewport {
        *self
            .viewport
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn set_viewport(&self, viewport: Viewport) {
        *self
            .viewport
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = viewport;
    }

    fn notice(&self) -> Option<StatusNotice> {
        self.notice
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn click(&self, x: f32, y: f32) {
        if self.menu_state().binding != ui::BindTarget::None {
            return;
        }
        self.click_internal(x, y);
    }

    #[cfg(debug_assertions)]
    fn diagnostic_message(&self, message: u32, x: i16, y: i16) {
        match message {
            0x8001 => {
                let mut config = self
                    .config
                    .get()
                    .map_or_else(Config::default, |config| (*config).clone());
                config.clean_view = !config.clean_view;
                self.config.set(config);
            }
            0x8002 => {
                let mut config = self
                    .config
                    .get()
                    .map_or_else(Config::default, |config| (*config).clone());
                config.show_menu = !config.show_menu;
                self.config.set(config);
            }
            0x8003 => self.shutdown.store(true, Ordering::Release),
            0x8005 => {
                let mut menu = self.menu_state();
                menu.tab = usize::from(x as u16).min(3);
                menu.wipe_armed = false;
                self.set_menu_state(menu);
            }
            0x8004 => self.click_internal(x as f32, y as f32),
            _ => {}
        }
    }

    fn click_internal(&self, x: f32, y: f32) {
        let mut config = self
            .config
            .get()
            .map_or_else(Config::default, |config| (*config).clone());
        let mut menu = self.menu_state();
        let mut notice: Option<StatusNotice> = None;
        match ui::hit_test_at(x, y, self.viewport(), menu.tab, menu.menu_offset) {
            ui::Hit::Tab(index) => {
                menu.tab = index;
                menu.wipe_armed = false;
            }
            ui::Hit::Checkbox(index) => {
                ui::toggle(&mut config, menu.tab, index);
                if menu.tab == 0 && index == 12 {
                    notice = Some(if config.clean_view {
                        "Чистый вид: оверлей скрыт · F3 возвращает".into()
                    } else {
                        "Оверлей снова отображается".into()
                    });
                }
            }
            ui::Hit::ColorCycle(index) => {
                ui::cycle_color(&mut config, index);
                notice = Some("Цвет изменён · F10 — сохранить".into());
            }
            ui::Hit::BoneCycle => ui::cycle_bone(&mut config),
            ui::Hit::BoneMask(index) if index < 9 => {
                config.aim_bones_mask ^= 1 << index;
                config.validate();
            }
            ui::Hit::Save => {
                notice = Some(match config.save() {
                    Ok(()) => StatusNotice::info("Настройки сохранены"),
                    Err(error) => StatusNotice::error(format!("Ошибка сохранения: {error}")),
                });
            }
            ui::Hit::Export => {
                notice = Some(match export_config(&config) {
                    Ok(Some(path)) => {
                        StatusNotice::info(format!("Конфиг экспортирован: {}", path.display()))
                    }
                    Ok(None) => StatusNotice::info("Экспорт отменён"),
                    Err(error) => StatusNotice::error(format!("Ошибка экспорта: {error}")),
                });
            }
            ui::Hit::Close => {
                config.show_menu = false;
                menu.binding = ui::BindTarget::None;
                menu.binding_block = None;
                menu.wipe_armed = false;
                notice = Some("Меню скрыто · клиент продолжает работать".into());
            }
            ui::Hit::Exit => self.shutdown.store(true, Ordering::Release),
            hit @ (ui::Hit::BindMenu | ui::Hit::BindAim) => {
                menu.binding = if matches!(hit, ui::Hit::BindMenu) {
                    ui::BindTarget::Menu
                } else {
                    ui::BindTarget::Aim
                };
                menu.binding_block = Some(1);
                SLIDER_ACTIVE.with(|active| active.set(ui::Hit::None));
                notice = Some("Нажмите клавишу или кнопку мыши · Esc — отмена".into());
            }
            ui::Hit::Wipe => {
                if menu.wipe_armed {
                    match crate::cleanup::request_removal() {
                        Ok(report) => {
                            notice = Some(StatusNotice::info(report.to_string()));
                            self.shutdown.store(true, Ordering::Release);
                        }
                        Err(error) => {
                            notice = Some(StatusNotice::error(error));
                            menu.wipe_armed = false;
                        }
                    }
                } else {
                    menu.wipe_armed = true;
                    notice = Some("Повторное нажатие: удалить клиент и выйти".into());
                }
            }
            ui::Hit::None | ui::Hit::Drag | ui::Hit::Slider(_) | ui::Hit::BoneMask(_) => {}
        }
        self.config.set(config);
        self.set_menu_state(menu);
        if let Some(notice) = notice {
            *self
                .notice
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(notice);
        }
    }

    fn slider(&self, x: f32, index: usize) {
        if self.menu_state().binding != ui::BindTarget::None {
            return;
        }
        let mut config = self
            .config
            .get()
            .map_or_else(Config::default, |config| (*config).clone());
        let menu = self.menu_state();
        let tab = menu.tab;
        let layout = ui::menu_layout_at(self.viewport(), tab, menu.menu_offset);
        ui::apply_slider(&mut config, tab, index, x, layout.sliders[index]);
        self.config.set(config);
    }
}

const WM_MOUSELEAVE: u32 = 0x02A3;

/// Runs only after the user explicitly clicks Export. The common dialog
/// returns a user-selected path; no background file or registry enumeration.
fn export_config(config: &Config) -> Result<Option<std::path::PathBuf>, String> {
    let mut path = wide("godplays.json");
    path.resize(32_768, 0);
    let filter = wide("JSON (*.json)\0*.json\0All files (*.*)\0*.*\0");
    let title = wide("Экспорт настроек godplays");
    let extension = wide("json");
    let mut dialog = OPENFILENAMEW {
        lStructSize: mem::size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: filter.as_ptr(),
        nFilterIndex: 1,
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        lpstrTitle: title.as_ptr(),
        Flags: OFN_DONTADDTORECENT | OFN_NOCHANGEDIR | OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST,
        lpstrDefExt: extension.as_ptr(),
        ..unsafe { mem::zeroed() }
    };
    if unsafe { GetSaveFileNameW(&mut dialog) } == 0 {
        let error = unsafe { CommDlgExtendedError() };
        return if error == 0 {
            Ok(None)
        } else {
            Err(format!(
                "GetSaveFileNameW: common dialog error 0x{error:04X}"
            ))
        };
    }
    let length = path
        .iter()
        .position(|character| *character == 0)
        .unwrap_or(path.len());
    let path = std::path::PathBuf::from(String::from_utf16_lossy(&path[..length]));
    config.export_to(&path).map(|()| Some(path))
}

thread_local! {
    static SLIDER_ACTIVE: Cell<ui::Hit> = const { Cell::new(ui::Hit::None) };
    static DRAG_ORIGIN: Cell<Option<(f32, f32, [f32; 2])>> = const { Cell::new(None) };
    static RECREATING_DRAWING: Cell<bool> = const { Cell::new(false) };
}

/// Both windows cover the same game client area, so input-local coordinates
/// are also drawing-client coordinates. The nonzero screen origin is excluded.
fn input_to_drawing_client(x: i32, y: i32) -> (f32, f32) {
    (x as f32, y as f32)
}

unsafe extern "system" fn input_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        let create = &*(lparam as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
        return DefWindowProcW(hwnd, message, wparam, lparam);
    }
    let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const InputState;
    let state = state.as_ref();
    match message {
        #[cfg(debug_assertions)]
        0x8001..=0x8005 => {
            if let Some(state) = state {
                let (x, y) = mouse_position(lparam);
                state.diagnostic_message(message, x as i16, y as i16);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let (x, y) = mouse_position(lparam);
            if let Some(state) = state {
                let (drawing_x, drawing_y) = input_to_drawing_client(x, y);
                let menu = state.menu_state();
                let slider = if menu.binding != ui::BindTarget::None {
                    ui::Hit::None
                } else {
                    match ui::hit_test_at(
                        drawing_x,
                        drawing_y,
                        state.viewport(),
                        menu.tab,
                        menu.menu_offset,
                    ) {
                        hit @ (ui::Hit::Slider(_) | ui::Hit::Drag) => hit,
                        _ => ui::Hit::None,
                    }
                };
                SLIDER_ACTIVE.with(|active| active.set(slider));
                match slider {
                    ui::Hit::Slider(index) => {
                        SetCapture(hwnd);
                        state.slider(drawing_x, index);
                    }
                    ui::Hit::Drag => {
                        SetCapture(hwnd);
                        DRAG_ORIGIN.with(|origin| {
                            origin.set(Some((drawing_x, drawing_y, menu.menu_offset)))
                        });
                    }
                    _ => state.click(drawing_x, drawing_y),
                }
            }
            0
        }
        WM_MOUSEMOVE => {
            let slider = SLIDER_ACTIVE.with(Cell::get);
            if wparam & 1 != 0 {
                match (state, slider) {
                    (Some(state), ui::Hit::Slider(index)) => state.slider(
                        input_to_drawing_client(mouse_position(lparam).0, 0).0,
                        index,
                    ),
                    (Some(state), ui::Hit::Drag) => {
                        let (x, y) = input_to_drawing_client(
                            mouse_position(lparam).0,
                            mouse_position(lparam).1,
                        );
                        DRAG_ORIGIN.with(|origin| {
                            if let Some((start_x, start_y, offset)) = origin.get() {
                                let mut menu = state.menu_state();
                                menu.menu_offset =
                                    [offset[0] + x - start_x, offset[1] + y - start_y];
                                state.set_menu_state(menu);
                            }
                        });
                    }
                    _ => {}
                }
            }
            let mut track = TRACKMOUSEEVENT {
                cbSize: mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            TrackMouseEvent(&mut track);
            0
        }
        WM_LBUTTONUP => {
            let slider = SLIDER_ACTIVE.with(Cell::get);
            if let (Some(state), ui::Hit::Slider(index)) = (state, slider) {
                state.slider(
                    input_to_drawing_client(mouse_position(lparam).0, 0).0,
                    index,
                );
            }
            SLIDER_ACTIVE.with(|active| active.set(ui::Hit::None));
            DRAG_ORIGIN.with(|origin| origin.set(None));
            ReleaseCapture();
            0
        }
        WM_MOUSELEAVE => {
            // Mouse capture keeps the slider active outside the small HWND.
            0
        }
        WM_CAPTURECHANGED => {
            SLIDER_ACTIVE.with(|active| active.set(ui::Hit::None));
            DRAG_ORIGIN.with(|origin| origin.set(None));
            0
        }
        WM_NCHITTEST => HTCLIENT as LRESULT,
        WM_SETCURSOR => {
            SetCursor(LoadCursorW(ptr::null_mut(), IDC_ARROW));
            1
        }
        WM_NCDESTROY => {
            if let Some(state) = state {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Arc::from_raw(state));
            }
            DefWindowProcW(hwnd, message, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

fn mouse_position(lparam: LPARAM) -> (i32, i32) {
    (
        (lparam as u32 & 0xFFFF) as u16 as i16 as i32,
        ((lparam as u32 >> 16) & 0xFFFF) as u16 as i16 as i32,
    )
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_DESTROY => {
            if !RECREATING_DRAWING.with(Cell::get) {
                PostQuitMessage(0);
            }
            0
        }
        WM_NCHITTEST => HTTRANSPARENT as LRESULT,
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_hides_menu_but_exit_terminates_client() {
        let config = Arc::new(Latest::default());
        config.set(Config::default());
        let shutdown = Arc::new(AtomicBool::new(false));
        let input = InputState::new(config.clone(), shutdown.clone());
        let close = ui::menu_layout(input.viewport(), 0).close;
        input.click(
            (close.left + close.right) / 2.0,
            (close.top + close.bottom) / 2.0,
        );
        assert!(!shutdown.load(Ordering::Acquire));
        assert!(!config.get().unwrap().show_menu);
        assert_eq!(input.menu_state().binding, ui::BindTarget::None);
        assert!(!input.menu_state().wipe_armed);

        let config = Config {
            show_menu: true,
            ..Config::default()
        };
        input.config.set(config);
        let exit = ui::menu_layout(input.viewport(), 0).exit;
        input.click(
            (exit.left + exit.right) / 2.0,
            (exit.top + exit.bottom) / 2.0,
        );
        assert!(shutdown.load(Ordering::Acquire));
    }

    #[test]
    fn alt_can_be_assigned_from_key_edges() {
        for key in [0x12_u32, 0xA4, 0xA5] {
            let mut down = [false; 256];
            down[key as usize] = true;
            let mut blocked = None;
            assert_eq!(
                binding_decision(ui::BindTarget::Aim, &mut blocked, 0x2D, &down, &[key],),
                BindingAction::Assign(key)
            );
        }
    }

    #[test]
    fn input_coordinates_ignore_window_screen_origin() {
        let viewport = Viewport {
            width: 900.0,
            height: 680.0,
        };
        let layout = ui::menu_layout_at(viewport, 0, [0.0, 0.0]);
        let first = layout.options[0];
        let (x, y) = input_to_drawing_client(
            ((first.left + first.right) / 2.0) as i32,
            ((first.top + first.bottom) / 2.0) as i32,
        );
        assert_eq!(ui::hit_test(x, y, viewport, 0), ui::Hit::Checkbox(0));
        let npc = layout.options[6];
        let (x, y) = input_to_drawing_client(
            ((npc.left + npc.right) / 2.0) as i32,
            ((npc.top + npc.bottom) / 2.0) as i32,
        );
        assert_eq!(ui::hit_test(x, y, viewport, 0), ui::Hit::Checkbox(6));
        let (x, _) = input_to_drawing_client(240, 0);
        let expected = ui::slider_distance(x, layout.sliders[0]);
        assert!(expected.is_finite());
        assert_eq!(mouse_position((26 << 16) | 5), (5, 26));
        assert_eq!(mouse_position(-1_i32 as u32 as isize), (-1, -1));
    }
}
