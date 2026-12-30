#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod aim;
mod canvas;
mod cleanup;
mod composition;
mod config;
mod display;
mod game;
mod history;
#[cfg(not(feature = "standalone"))]
mod license;
mod memory;
mod menu;
mod overlay;
mod process;
mod projection;
mod signatures;
mod ui;

use std::{
    env,
    fs::OpenOptions,
    io::Write,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use config::Config;
use game::{GameReader, Snapshot};
use overlay::Overlay;
use process::Process;
use ui::Latest;

static DIAGNOSTICS_ENABLED: AtomicBool = AtomicBool::new(false);

fn main() {
    let arguments: Vec<String> = env::args().skip(1).collect();
    let diagnosing = arguments.iter().any(|argument| argument == "--diagnose");
    if diagnosing {
        DIAGNOSTICS_ENABLED.store(true, Ordering::Release);
        let log = diagnostic_path();
        if !cfg!(debug_assertions) {
            std::panic::set_hook(Box::new(|info| {
                diagnostic(diagnostic_path().as_deref(), &format!("panic: {info}"));
            }));
        }
        if let Err(error) = run(&arguments) {
            diagnostic(log.as_deref(), &format!("fatal: {error}"));
            let log_text = log
                .as_ref()
                .map_or_else(|| "недоступен".into(), |path| path.display().to_string());
            show_error(&format!("{error}\n\nDiagnostic log: {log_text}"));
        }
        diagnostic(log.as_deref(), "exit");
        return;
    }
    if let Err(error) = run(&arguments) {
        show_error(&error);
    }
}

fn run(arguments: &[String]) -> Result<(), String> {
    #[cfg(debug_assertions)]
    if arguments.iter().any(|argument| argument == "--inspect") {
        let frames = arguments
            .windows(2)
            .find(|pair| pair[0] == "--frames")
            .and_then(|pair| pair[1].parse::<u32>().ok())
            .unwrap_or(5)
            .clamp(1, 120);
        inspect(frames);
        return Ok(());
    }
    #[cfg(debug_assertions)]
    if arguments
        .iter()
        .any(|argument| argument == "--overlay-check")
    {
        let config = Arc::new(Latest::default());
        config.set(Config::default());
        let snapshot = Arc::new(Latest::default());
        snapshot.set(Snapshot::Searching("DComp overlay check".into()));
        let connected_pid = Arc::new(Mutex::new(None));
        let shutdown = Arc::new(AtomicBool::new(false));
        let tracking = arguments
            .iter()
            .any(|argument| argument == "--attach-check")
            .then(|| spawn_window_tracking(connected_pid.clone(), shutdown.clone()));
        let overlay = Overlay::new(snapshot, config, connected_pid, shutdown.clone())?
            .composition()
            .require_target()
            .diagnostic_controls();
        let overlay = if arguments.iter().any(|argument| argument == "--desktop") {
            overlay.desktop_for_check()
        } else {
            overlay
        };
        let overlay = if arguments.iter().any(|argument| argument == "--layered") {
            overlay.use_layered_for_check()
        } else {
            overlay
        };
        let result = overlay.run();
        shutdown.store(true, Ordering::Release);
        if let Some(tracking) = tracking {
            tracking
                .join()
                .map_err(|_| "window tracking test thread panicked".to_owned())?;
        }
        return result;
    }
    if arguments.iter().any(|argument| argument == "--version") {
        println!("godplays-esp {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    #[cfg(debug_assertions)]
    if arguments
        .iter()
        .any(|argument| argument == "--composition-check")
    {
        return composition_check().map_err(|error| {
            eprintln!("{error}");
            std::process::exit(1);
        });
    }
    #[cfg(debug_assertions)]
    if arguments.iter().any(|argument| argument == "--ui-check") {
        return ui_check();
    }
    #[cfg(debug_assertions)]
    if let Some(pid) = arguments
        .windows(2)
        .find(|pair| pair[0] == "--test-pid")
        .and_then(|pair| pair[1].parse::<u32>().ok())
    {
        run_window_tracking_test(pid);
        return Ok(());
    }
    #[cfg(not(feature = "standalone"))]
    validate_license()?;
    validate_game()?;
    let config = Arc::new(Latest::default());
    config.set(Config::load());
    let snapshot = Arc::new(Latest::default());
    snapshot.set(Snapshot::Searching("Поиск GTA V".into()));
    let connected_pid = Arc::new(Mutex::new(None));
    let shutdown = Arc::new(AtomicBool::new(false));
    let reader = spawn_reader(
        snapshot.clone(),
        config.clone(),
        connected_pid.clone(),
        shutdown.clone(),
    )?;
    let result = Overlay::new(snapshot, config, connected_pid, shutdown.clone())
        .map(|overlay| {
            if arguments.iter().any(|argument| argument == "--composition") {
                overlay.composition()
            } else {
                overlay
            }
        })
        .and_then(Overlay::run);
    shutdown.store(true, Ordering::Release);
    reader
        .join()
        .map_err(|_| "reader thread panicked".to_owned())?;
    result
}

#[cfg(not(feature = "standalone"))]
fn validate_license() -> Result<(), String> {
    // This check runs offline before any game process access. On failure the
    // dialog can copy the recipient's HWID without creating auxiliary files.
    license::enforce().inspect_err(|error| license::show_license_error(error))
}

fn validate_game() -> Result<(), String> {
    let processes = Process::discover().map_err(|error| format!("Поиск GTA V: {error}"))?;
    let info = processes
        .into_iter()
        .next()
        .ok_or_else(|| "GTA V не запущена. Сначала запустите игру, затем godplays.".to_owned())?;
    let process = Process::open(info).map_err(|error| format!("Подключение к GTA V: {error}"))?;
    process.validate_build().map(|_| ())
}

fn diagnostic_path() -> Option<std::path::PathBuf> {
    config::storage_directory()
        .ok()
        .map(|directory| directory.join("godplays-diagnostic.log"))
}

fn diagnostic(path: Option<&std::path::Path>, message: &str) {
    if !DIAGNOSTICS_ENABLED.load(Ordering::Acquire) {
        return;
    }
    let Some(path) = path else {
        return;
    };
    if let Some(parent) = path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return;
        }
    }
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{timestamp} pid={} {message}", std::process::id());
    }
}

fn show_error(error: &str) {
    let message: Vec<u16> = format!("Godplays ESP\n\n{error}")
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let title: Vec<u16> = "Godplays ESP".encode_utf16().chain(Some(0)).collect();
    unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW(
            std::ptr::null_mut(),
            message.as_ptr(),
            title.as_ptr(),
            0x10,
        );
    }
}

fn spawn_reader(
    snapshots: Arc<Latest<Snapshot>>,
    config: Arc<Latest<Config>>,
    connected_pid: Arc<Mutex<Option<u32>>>,
    shutdown: Arc<AtomicBool>,
) -> Result<thread::JoinHandle<()>, String> {
    thread::Builder::new()
        .name("godplays-reader".into())
        .spawn(move || {
            let mut reader: Option<GameReader<Process>> = None;
            let mut last_discovery = Instant::now() - Duration::from_secs(10);
            let mut last_status = Instant::now() - Duration::from_secs(10);
            let mut last_error = String::new();
            let mut last_target: Option<(String, u32, u64)> = None;
            let mut last_opened: Option<(u32, u64)> = None;
            let mut frame_reported = false;
            let mut failed_reads = 0_u32;
            while !shutdown.load(Ordering::Acquire) {
                let settings = config.get().unwrap_or_else(|| Arc::new(Config::default()));
                if reader.is_none() {
                    if last_discovery.elapsed() >= Duration::from_millis(1000) {
                        last_discovery = Instant::now();
                        match Process::discover().and_then(|processes| {
                            let info = processes.into_iter().next().ok_or(
                                crate::memory::MemoryError::Os {
                                    operation: "GTA V not running",
                                    code: 0,
                                },
                            )?;
                            let target = (info.name.clone(), info.pid, info.base);
                            if last_target.as_ref() != Some(&target) {
                                crate::diagnostic(
                                    crate::diagnostic_path().as_deref(),
                                    &format!(
                                        "discovered {} pid={} base=0x{:X}",
                                        info.name, info.pid, info.base
                                    ),
                                );
                                last_target = Some(target);
                                last_opened = None;
                            }
                            let process = Process::open(info)?;
                            let opened = (process.pid, process.base);
                            if last_opened != Some(opened) {
                                crate::diagnostic(
                                    crate::diagnostic_path().as_deref(),
                                    &format!(
                                        "process opened pid={} base=0x{:X}",
                                        process.pid, process.base
                                    ),
                                );
                                last_opened = Some(opened);
                            }
                            Ok(process)
                        }) {
                            Ok(process) => match process.validate_build() {
                                Ok(profile) => {
                                    crate::diagnostic(
                                        crate::diagnostic_path().as_deref(),
                                        &format!("runtime profile: {}", profile.name),
                                    );
                                    let pid = process.pid;
                                    let name = process.name.clone();
                                    *connected_pid
                                        .lock()
                                        .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                                        Some(pid);
                                    snapshots.set(Snapshot::Connected { process: name, pid });
                                    reader = Some(GameReader::new(process, profile));
                                    frame_reported = false;
                                    failed_reads = 0;
                                    last_error.clear();
                                }
                                Err(error) => {
                                    if error != last_error {
                                        crate::diagnostic(
                                            crate::diagnostic_path().as_deref(),
                                            &format!(
                                                "validate build pid={} base=0x{:X}: {error}",
                                                process.pid, process.base
                                            ),
                                        );
                                        last_error = error.clone();
                                    }
                                    snapshots.set(Snapshot::Error(error));
                                }
                            },
                            Err(error) => {
                                let text = error.to_string();
                                if !matches!(
                                    error,
                                    crate::memory::MemoryError::Os {
                                        operation: "GTA V not running",
                                        ..
                                    }
                                ) && text != last_error
                                {
                                    crate::diagnostic(
                                        crate::diagnostic_path().as_deref(),
                                        &format!("discovery/open process: {text}"),
                                    );
                                    last_error = text;
                                }
                                *connected_pid
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
                                if last_status.elapsed() >= Duration::from_secs(1) {
                                    snapshots.set(Snapshot::Searching(match error {
                                        crate::memory::MemoryError::Os {
                                            operation: "GTA V not running",
                                            ..
                                        } => "Поиск GTA V".into(),
                                        _ => error.to_string(),
                                    }));
                                    last_status = Instant::now();
                                }
                            }
                        }
                    }
                    thread::sleep(Duration::from_millis(100));
                    continue;
                }
                if let Some(active) = &mut reader {
                    match active.read_frame(&settings) {
                        Ok(frame) => {
                            if !frame_reported || failed_reads > 0 {
                                crate::diagnostic(
                                    crate::diagnostic_path().as_deref(),
                                    &format!(
                                        "read frame {}: {} entities, local={}",
                                        if frame_reported { "recovered" } else { "ok" },
                                        frame.entities.len(),
                                        frame.local_position.is_some()
                                    ),
                                );
                                frame_reported = true;
                            }
                            failed_reads = 0;
                            last_error.clear();
                            snapshots.set(Snapshot::Frame(Arc::new(frame)));
                        }
                        Err(error) => {
                            failed_reads = failed_reads.saturating_add(1);
                            if error != last_error {
                                crate::diagnostic(
                                    crate::diagnostic_path().as_deref(),
                                    &format!("read frame: {error}"),
                                );
                                last_error = error.clone();
                            }
                            // Loading screens and world transitions can invalidate a pointer
                            // for a few frames. Keep the last complete ESP frame and the
                            // existing read-only handle instead of flashing zero entities.
                            // Only sustained failure reconnects, so incompatible offsets do
                            // not turn into a handle/reconnect loop either.
                            // Keep the last complete frame for ESP only. Marking it stale
                            // clears the Aim target instead of moving to old coordinates.
                            if let Some(Snapshot::Frame(frame)) = snapshots.get().as_deref() {
                                let mut stale = (**frame).clone();
                                stale.fresh = false;
                                stale.read_error = Some(error.clone());
                                snapshots.set(Snapshot::Frame(Arc::new(stale)));
                            } else if failed_reads == 1 {
                                // Never report an attached process with zero entities
                                // when no complete frame has actually been read.
                                snapshots.set(Snapshot::Error(error.clone()));
                            }
                            if failed_reads >= 250 {
                                *connected_pid
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
                                snapshots.set(Snapshot::Error(error));
                                reader = None;
                                failed_reads = 0;
                            }
                        }
                    }
                }
                let delay = if settings.enabled { 8 } else { 100 };
                thread::sleep(Duration::from_millis(delay));
            }
            drop(reader);
            *connected_pid
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        })
        .map_err(|error| format!("create reader thread: {error}"))
}

#[cfg(debug_assertions)]
fn spawn_window_tracking(
    connected_pid: Arc<Mutex<Option<u32>>>,
    shutdown: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("godplays-window-test".into())
        .spawn(move || {
            let mut last_poll = Instant::now() - Duration::from_secs(1);
            let mut window = None;
            while !shutdown.load(Ordering::Acquire) {
                if last_poll.elapsed() >= Duration::from_millis(50) {
                    last_poll = Instant::now();
                    let current = *connected_pid
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    if window.as_ref().is_some_and(|window: &process::GameWindow| {
                        window.process_id() != current.unwrap_or(0)
                    }) {
                        window = None;
                    }
                    let active = current.filter(|pid| {
                        let tracker = window.get_or_insert_with(|| process::GameWindow::new(*pid));
                        tracker.client_area().is_some()
                    });
                    let discovered = active.or_else(process::discover_test_window);
                    *connected_pid
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = discovered;
                }
                thread::sleep(Duration::from_millis(10));
            }
            *connected_pid
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        })
        .expect("window tracking test thread")
}

#[cfg(debug_assertions)]
fn composition_check() -> Result<(), String> {
    use std::{mem, ptr};
    use windows_sys::Win32::{
        Foundation::{GetLastError, HWND},
        Graphics::Gdi::UpdateWindow,
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, PeekMessageW,
            RegisterClassExW, SetWindowPos, ShowWindow, TranslateMessage, PM_REMOVE, SWP_NOMOVE,
            SWP_NOSIZE, SWP_NOZORDER, SW_SHOWNORMAL, WM_QUIT, WNDCLASSEXW,
            WS_EX_NOREDIRECTIONBITMAP, WS_OVERLAPPEDWINDOW,
        },
    };

    unsafe extern "system" fn procedure(
        hwnd: HWND,
        message: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    let name: Vec<u16> = "GodplaysCompositionCheck"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let class = WNDCLASSEXW {
        cbSize: mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(procedure),
        hInstance: unsafe { GetModuleHandleW(ptr::null()) },
        lpszClassName: name.as_ptr(),
        ..unsafe { mem::zeroed() }
    };
    if unsafe { RegisterClassExW(&class) } == 0 {
        let code = unsafe { GetLastError() };
        return Err(format!(
            "composition check window class: Win32 error {code}"
        ));
    }
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            name.as_ptr(),
            name.as_ptr(),
            WS_OVERLAPPEDWINDOW,
            40,
            40,
            640,
            480,
            ptr::null_mut(),
            ptr::null_mut(),
            GetModuleHandleW(ptr::null()),
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        let code = unsafe { GetLastError() };
        return Err(format!("composition check window: Win32 error {code}"));
    }
    unsafe {
        ShowWindow(hwnd, SW_SHOWNORMAL);
        UpdateWindow(hwnd);
    }
    unsafe {
        SetWindowPos(
            hwnd,
            ptr::null_mut(),
            0,
            0,
            640,
            480,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
        )
    };
    let result = (|| -> Result<(), String> {
        let mut canvas = canvas::Canvas::new(640, 480)?;
        canvas.clear();
        canvas.fill_rect(40.0, 40.0, 600.0, 440.0, canvas::Rgba(12, 20, 32, 240));
        canvas.rect(40.0, 40.0, 600.0, 440.0, canvas::Rgba::CYAN, 2.0);
        canvas.text(
            65.0,
            65.0,
            "DirectComposition check",
            canvas::Rgba::WHITE,
            false,
            true,
        );
        let mut renderer = composition::CompositionRenderer::new(hwnd)?;
        for frame in 0..12 {
            if frame == 6 {
                unsafe {
                    SetWindowPos(
                        hwnd,
                        ptr::null_mut(),
                        0,
                        0,
                        320,
                        240,
                        SWP_NOMOVE | SWP_NOZORDER,
                    );
                }
                canvas = canvas::Canvas::new(320, 240)?;
                canvas.clear();
                canvas.fill_rect(20.0, 20.0, 300.0, 220.0, canvas::Rgba(12, 20, 32, 240));
                canvas.rect(20.0, 20.0, 300.0, 220.0, canvas::Rgba::CYAN, 2.0);
                canvas.text(
                    40.0,
                    40.0,
                    "DComp: 320 x 240",
                    canvas::Rgba::WHITE,
                    true,
                    true,
                );
            }
            if frame == 0 || frame == 6 {
                renderer.verify_next_frame();
            }
            renderer.present(hwnd, &canvas)?;
            println!("composition frame presented");
            let mut message = unsafe { mem::zeroed() };
            while unsafe { PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
                if message.message == WM_QUIT {
                    unsafe { DestroyWindow(hwnd) };
                    return Err("Проверка composition остановлена".into());
                }
                unsafe {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            thread::sleep(Duration::from_millis(250));
        }
        Ok(())
    })();
    if let Err(error) = &result {
        eprintln!("composition check: {error}");
    }
    unsafe { DestroyWindow(hwnd) };
    result?;
    println!("composition check completed");
    Ok(())
}

#[cfg(debug_assertions)]
fn ui_check() -> Result<(), String> {
    use std::{mem, ptr};
    use windows_sys::Win32::{
        Foundation::HWND,
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DispatchMessageW, PeekMessageW, RegisterClassExW,
            ShowWindow, TranslateMessage, PM_REMOVE, SW_SHOWNOACTIVATE, WM_QUIT, WNDCLASSEXW,
            WS_EX_LAYERED, WS_POPUP,
        },
    };
    unsafe extern "system" fn procedure(
        hwnd: HWND,
        message: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        DefWindowProcW(hwnd, message, wparam, lparam)
    }
    let name: Vec<u16> = "Godplays UI check\0".encode_utf16().collect();
    let class = WNDCLASSEXW {
        cbSize: mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(procedure),
        hInstance: unsafe { GetModuleHandleW(ptr::null()) },
        lpszClassName: name.as_ptr(),
        ..unsafe { mem::zeroed() }
    };
    if unsafe { RegisterClassExW(&class) } == 0 {
        return Err("Не удалось зарегистрировать тестовое окно".into());
    }
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED,
            name.as_ptr(),
            name.as_ptr(),
            WS_POPUP,
            40,
            40,
            1200,
            800,
            ptr::null_mut(),
            ptr::null_mut(),
            GetModuleHandleW(ptr::null()),
            ptr::null(),
        )
    };
    if hwnd.is_null() {
        return Err("Не удалось создать тестовое окно".into());
    }
    unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
    let mut canvas = canvas::Canvas::new(1184, 761)?;
    ui::draw(
        &mut canvas,
        &Snapshot::Connected {
            process: "GTA5.exe".into(),
            pid: 1234,
        },
        &Config::default(),
        ui::MenuState::default(),
        None,
        None,
        ui::Viewport {
            width: 1184.0,
            height: 761.0,
        },
    );
    let result = unsafe { overlay::present(hwnd, &canvas) };
    let deadline = Instant::now() + Duration::from_secs(12);
    while Instant::now() < deadline {
        unsafe { overlay::present(hwnd, &canvas)? };
        unsafe {
            let mut message = mem::zeroed();
            while PeekMessageW(&mut message, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                if message.message == WM_QUIT {
                    break;
                }
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    unsafe { windows_sys::Win32::UI::WindowsAndMessaging::DestroyWindow(hwnd) };
    result
}

#[cfg(debug_assertions)]
fn run_window_tracking_test(pid: u32) {
    let tracking_pid = (pid != 0).then_some(pid);
    let config = Arc::new(Latest::default());
    let mut settings = Config::load();
    settings.show_menu = true;
    config.set(settings);
    let snapshot = Arc::new(Latest::default());
    snapshot.set(Snapshot::Connected {
        process: "window tracking test".into(),
        pid,
    });
    let connected_pid = Arc::new(Mutex::new(tracking_pid));
    let shutdown = Arc::new(AtomicBool::new(false));
    let reader = spawn_window_tracking(connected_pid.clone(), shutdown.clone());
    let result = Overlay::new(snapshot, config, connected_pid, shutdown.clone())
        .map(Overlay::require_target)
        .and_then(Overlay::run);
    shutdown.store(true, Ordering::Release);
    let _ = reader.join();
    if let Err(error) = result {
        crate::diagnostic(
            crate::diagnostic_path().as_deref(),
            &format!("window tracking test: {error}"),
        );
        eprintln!("window tracking test: {error}");
    }
}

#[cfg(debug_assertions)]
fn inspect(frames: u32) {
    match Process::discover() {
        Ok(processes) => {
            if processes.is_empty() {
                println!("GTA V is not running");
                return;
            }
            for info in processes {
                println!("{} PID={} base=0x{:X}", info.name, info.pid, info.base);
                match Process::open(info) {
                    Ok(process) => {
                        let area = process::game_client_area(process.pid);
                        let viewport = match area {
                            Some(area) => {
                                println!(
                                    "client=({}, {}) {}x{}",
                                    area.left, area.top, area.width, area.height
                                );
                                crate::ui::Viewport {
                                    width: area.width as f32,
                                    height: area.height as f32,
                                }
                            }
                            None => {
                                println!("client=unavailable; using diagnostic viewport 1920x1080");
                                crate::ui::Viewport {
                                    width: 1920.0,
                                    height: 1080.0,
                                }
                            }
                        };
                        match process.validate_build() {
                            Ok(profile) => {
                                let mut reader = GameReader::new(process, profile);
                                for _ in 0..frames {
                                    match reader.read_frame(&Config {
                                        npcs: true,
                                        ..Config::default()
                                    }) {
                                        Ok(frame) => print_inspection_frame(&frame, viewport),
                                        Err(error) => println!("read error: {error}"),
                                    }
                                    thread::sleep(Duration::from_millis(100));
                                }
                            }
                            Err(error) => println!("build error: {error}"),
                        }
                    }
                    Err(error) => println!("open error: {error}"),
                }
            }
        }
        Err(error) => println!("discovery error: {error}"),
    }
}

#[cfg(debug_assertions)]
fn print_inspection_frame(frame: &game::Frame, viewport: crate::ui::Viewport) {
    println!(
        "frame={} entities={} active={} rejected={} reads={} capacity={} current={}",
        frame.number,
        frame.entities.len(),
        frame.active_entries,
        frame.rejected,
        frame.read_calls,
        frame.replay.capacity,
        frame.replay.current,
    );
    println!("camera={:?}", frame.camera.0);
    for entity in &frame.entities {
        let origin = crate::projection::project(&frame.camera, entity.position, viewport);
        println!(
            "  id={} pointer=0x{:X} kind={:?} relation={:?} hp={:.1} distance={:.1} visible={} name={} position=({:.2},{:.2},{:.2}) bones={} origin={:?}",
            entity.id,
            entity.pointer,
            entity.kind,
            entity.relation,
            entity.health,
            entity.distance,
            entity.visible,
            entity.name.as_deref().unwrap_or("<unresolved>"),
            entity.position.x,
            entity.position.y,
            entity.position.z,
            entity.bones.iter().filter(|bone| bone.is_some()).count(),
            origin,
        );
        for (index, diagnostic) in entity.bone_diagnostics.iter().enumerate() {
            let screen = entity.bones[index]
                .and_then(|bone| crate::projection::project(&frame.camera, bone, viewport));
            println!(
                "    bone[{}] local=({:.6},{:.6},{:.6}) transformed=({:.6},{:.6},{:.6}) accepted={} screen={:?} reason={}",
                index,
                diagnostic.local.x,
                diagnostic.local.y,
                diagnostic.local.z,
                diagnostic.transformed.x,
                diagnostic.transformed.y,
                diagnostic.transformed.z,
                entity.bones[index].is_some(),
                screen,
                diagnostic.rejection.unwrap_or("accepted"),
            );
        }
    }
}
