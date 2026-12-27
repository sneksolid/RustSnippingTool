//! Application lifecycle, capture, editing and export coordination.
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::{
    MB_ICONERROR, MB_OK, MessageBoxW, SW_HIDE, SW_SHOWNORMAL, ShowWindow,
};
use windows::core::PCWSTR;

use crate::capture::CaptureOptions;
use crate::editor::export::Snapshot;
use crate::editor::{Command, Editor, Point};
use crate::error::Result;
use crate::gfx::GraphicsStack;
use crate::gfx::theme::Theme;
use crate::io::{Job, Outcome, Session, Worker};
use crate::overlay::{SelectionMode, run_selection_overlay};
use crate::platform::dpi::SizePx;
use crate::platform::resident::{InstanceLock, ResidentAction};
use crate::platform::shortcuts::{self, Hotkeys};
use crate::platform::window::{self, MainWindow, WindowConfig, WindowEvent};
use crate::settings::{SavePolicy, Settings};
use crate::ui::{
    WindowChrome,
    file_bar::{self, Action},
};
use crate::{log_error, log_info, log_warn};

struct AppView {
    graphics: Option<GraphicsStack>,
    editor: Option<Editor>,
    session: Option<Arc<Session>>,
    worker: Option<Worker>,
    settings: Settings,
    pressed: Option<Action>,
    size: SizePx,
    dpi: u32,
    minimized: bool,
    note: String,
    hwnd: HWND,
    theme: Theme,
    background: bool,
    shortcut_status: String,
    hotkeys: Option<shortcuts::Hotkeys>,
    capture_active: bool,
}

impl AppView {
    fn show_window(&mut self) -> Result<()> {
        if self.graphics.is_none() {
            self.graphics = Some(GraphicsStack::create(self.hwnd, self.size, self.dpi)?);
        }
        self.background = false;
        // SAFETY: The main window remains alive while resident.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNORMAL);
        }
        Ok(())
    }

    fn hide_to_background(&mut self) {
        self.background = true;
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        if let Some(graphics) = self.graphics.take() {
            graphics.shutdown();
        }
        self.stop_idle_worker();
    }

    fn stop_idle_worker(&mut self) {
        if self.background
            && self.worker.as_ref().is_some_and(Worker::is_idle)
            && let Some(mut worker) = self.worker.take()
        {
            worker.shutdown();
        }
    }

    fn dimensions(&self) -> (f32, f32) {
        let scale = self.dpi.max(1) as f32 / 96.0;
        (
            self.size.width as f32 / scale,
            self.size.height as f32 / scale,
        )
    }

    fn status(&mut self, text: String) {
        log_info!("{text}");
        self.note = text.clone();
        if let Some(editor) = self.editor.as_mut() {
            editor.status = text;
        }
    }

    fn submit(&mut self, job: Job) {
        if self.worker.is_none() {
            self.worker = Some(Worker::new(self.hwnd));
        }
        let result = self
            .worker
            .as_ref()
            .ok_or_else(|| crate::error::AppError::message("export", "worker unavailable"))
            .and_then(|worker| worker.submit(job));
        if let Err(e) = result {
            self.status(format!("Export failed: {e}"));
        }
    }

    fn close_editor(&mut self) -> bool {
        if let Some(editor) = self.editor.as_mut() {
            editor.cancel_gesture();
        }
        match self.settings.save_policy {
            SavePolicy::Automatic => {
                let final_job = self.session.as_ref().zip(self.editor.as_ref()).and_then(
                    |(session, editor)| {
                        final_snapshot_if_edited(editor)
                            .map(|snapshot| Job::Final(Arc::clone(session), snapshot))
                    },
                );
                if let Some(job) = final_job {
                    self.status("Saving edited screenshot…".into());
                    self.submit(job);
                }
            }
            SavePolicy::Ask => {
                let (Some(session), Some(editor)) = (&self.session, &self.editor) else {
                    self.hide_to_background();
                    return true;
                };
                let snapshot = Snapshot::from(&editor.doc);
                match shortcuts::save_as(
                    self.hwnd,
                    &self.settings.destination,
                    &session.suggested_name(),
                ) {
                    Ok(Some(path)) => {
                        let session = Arc::clone(session);
                        self.status("Saving screenshot…".into());
                        self.submit(Job::Save(session, snapshot, Some(path)));
                    }
                    Ok(None) => return false,
                    Err(err) => {
                        show_error(self.hwnd, &format!("Save As failed:\n\n{err}"));
                        return false;
                    }
                }
            }
            SavePolicy::Never => {}
        }
        self.hide_to_background();
        true
    }

    fn drain_exports(&mut self) {
        let mut outcomes = Vec::new();
        if let Some(worker) = &self.worker {
            outcomes.extend(worker.results.try_iter());
        }
        for outcome in outcomes {
            match outcome {
                Outcome::Saved(message) => self.status(message),
                Outcome::Failed(message) => {
                    self.status(format!("Export failed: {message}"));
                    if self.background
                        && self.editor.is_some()
                        && let Err(err) = self.show_window()
                    {
                        log_error!("could not reopen editor after export failure: {err}");
                    }
                    show_error(
                        self.hwnd,
                        &format!("Screenshot export failed.\n\n{message}"),
                    );
                }
                Outcome::Clipboard { bitmap, png } => {
                    match crate::platform::clipboard::publish(self.hwnd, &bitmap, &png) {
                        Ok(()) => self.status("Screenshot copied to clipboard".into()),
                        Err(e) => self.status(format!("Clipboard failed: {e}")),
                    }
                }
            }
        }
        self.stop_idle_worker();
    }

    fn action(&mut self, action: Action) {
        match action {
            Action::New => {}
            Action::Settings => {
                match crate::settings_ui::show(self.hwnd, &mut self.settings, &self.shortcut_status)
                {
                    Ok(true) => {
                        let errors = self
                            .hotkeys
                            .as_mut()
                            .map(|hotkeys| hotkeys.apply(&self.settings.hotkeys))
                            .unwrap_or_default();
                        self.shortcut_status = if errors.is_empty() {
                            "Registered shortcuts are shown in the list. Windows may reserve some keys.".into()
                        } else {
                            format!("Unavailable: {}", errors.join("; "))
                        };
                        if errors.is_empty() {
                            self.status(format!(
                                "Settings saved. Screenshot folder: {}",
                                self.settings.destination.display()
                            ));
                        } else {
                            show_error(
                                self.hwnd,
                                &format!(
                                    "One or more shortcuts could not be registered:\n\n{}",
                                    errors.join("\n")
                                ),
                            );
                        }
                    }
                    Ok(false) => {}
                    Err(e) => self.status(format!("Settings failed: {e}")),
                }
            }
            Action::Save | Action::SaveAs | Action::Copy => {
                let Some(editor) = &self.editor else { return };
                let snapshot = Snapshot::from(&editor.doc);
                if action == Action::Copy {
                    self.status("Copying screenshot…".into());
                    self.submit(Job::Copy(snapshot));
                    return;
                }
                let Some(session) = self.session.as_ref().map(Arc::clone) else {
                    return;
                };
                let selected = if action == Action::SaveAs {
                    match shortcuts::save_as(
                        self.hwnd,
                        &self.settings.destination,
                        &session.suggested_name(),
                    ) {
                        Ok(Some(path)) => Some(path),
                        Ok(None) => return,
                        Err(e) => {
                            self.status(format!("Save As failed: {e}"));
                            return;
                        }
                    }
                } else {
                    None
                };
                self.status("Saving screenshot…".into());
                self.submit(Job::Save(session, snapshot, selected));
            }
        }
    }

    fn render(&mut self, chrome: &WindowChrome) {
        if self.minimized || self.size.width == 0 || self.size.height == 0 {
            return;
        }
        let Some(graphics) = self.graphics.as_mut() else {
            return;
        };
        let result = if let Some(editor) = self.editor.as_ref() {
            graphics.present_editor_frame(&self.theme, chrome, editor)
        } else {
            let body = self.note.clone();
            graphics.present_shell_frame(&self.theme, chrome, &body)
        };
        if let Err(err) = result {
            log_error!("frame presentation failed: {err}");
        }
    }

    fn event(&mut self, event: WindowEvent, chrome: &WindowChrome) -> Option<Action> {
        let mut action = None;
        match event {
            WindowEvent::Resized { size_px, minimized } => {
                self.size = size_px;
                self.minimized = minimized;
                if !minimized
                    && let Some(gfx) = self.graphics.as_mut()
                    && let Err(err) = gfx.resize(size_px, self.dpi)
                {
                    log_error!("resize failed: {err}");
                }
            }
            WindowEvent::DpiChanged { dpi, size_px } => {
                self.dpi = dpi;
                self.size = size_px;
                if let Some(gfx) = self.graphics.as_mut()
                    && let Err(err) = gfx.resize(size_px, dpi)
                {
                    log_error!("DPI resize failed: {err}");
                }
            }
            WindowEvent::PointerDown { x, y } => {
                self.pressed = file_bar::hit(self.editor.is_some(), x, y);
                if self.pressed.is_none() {
                    let (w, h) = self.dimensions();
                    if let Some(editor) = self.editor.as_mut() {
                        editor.down(Point::new(x, y), editor.view(w, h));
                    }
                }
            }
            WindowEvent::PointerMove { x, y } => {
                let (w, h) = self.dimensions();
                if let Some(editor) = self.editor.as_mut()
                    && editor.gesture_active()
                {
                    editor.motion(Point::new(x, y), editor.view(w, h));
                } else {
                    return None;
                }
            }
            WindowEvent::PointerUp { x, y } => {
                if let Some(pressed) = self.pressed.take() {
                    if file_bar::hit(self.editor.is_some(), x, y) == Some(pressed) {
                        action = Some(pressed);
                    }
                } else {
                    let (w, h) = self.dimensions();
                    if let Some(editor) = self.editor.as_mut()
                        && editor.gesture_active()
                    {
                        editor.up(Point::new(x, y), editor.view(w, h));
                    }
                }
            }
            WindowEvent::CaptureLost => {
                self.pressed = None;
                if let Some(editor) = self.editor.as_mut()
                    && editor.gesture_active()
                {
                    editor.cancel_gesture();
                }
            }
            WindowEvent::PanDown { x, y } => {
                let (w, h) = self.dimensions();
                if let Some(editor) = self.editor.as_mut() {
                    editor.start_pan(Point::new(x, y), editor.view(w, h));
                }
            }
            WindowEvent::PanUp => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.end_pan();
                }
            }
            WindowEvent::EditorKey { vk, control, shift } => {
                if vk == 0x71 {
                    action = Some(Action::Settings);
                } else if control && vk == b'S' as u16 {
                    action = Some(if shift { Action::SaveAs } else { Action::Save });
                } else if control && vk == b'C' as u16 {
                    action = Some(Action::Copy);
                } else if control && let Some(editor) = self.editor.as_mut() {
                    let (w, h) = (
                        self.size.width as f32 / (self.dpi as f32 / 96.0),
                        self.size.height as f32 / (self.dpi as f32 / 96.0),
                    );
                    let cmd = if vk == b'Z' as u16 {
                        Command::Undo
                    } else {
                        Command::Redo
                    };
                    editor.command(cmd, editor.view(w, h));
                }
            }
            WindowEvent::ExportReady => self.drain_exports(),
            WindowEvent::Closing => {
                if let Some(editor) = self.editor.as_mut() {
                    editor.cancel_gesture();
                }
                return None;
            }
            WindowEvent::Paint => {}
            WindowEvent::Hotkey(_)
            | WindowEvent::RequestCapture
            | WindowEvent::CloseRequested
            | WindowEvent::Resident(_) => return None,
        }
        self.render(chrome);
        action
    }
}

fn capture(events: &Rc<RefCell<AppView>>, mode: SelectionMode, chrome: &WindowChrome) {
    let hwnd = {
        let mut app = events.borrow_mut();
        if app.capture_active {
            log_info!("ignoring capture shortcut while a selection is active");
            return;
        }
        if app.editor.is_some() && !app.close_editor() {
            return;
        }
        app.capture_active = true;
        app.hwnd
    };
    // SAFETY: The live main window must be hidden before the frozen desktop is captured.
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    let result = run_selection_overlay(
        mode,
        CaptureOptions {
            include_cursor: true,
        },
        &[hwnd],
    );
    if let Ok(Some(res)) = &result {
        let center = POINT {
            x: res
                .output
                .origin_x
                .saturating_add((res.output.bitmap.width() / 2) as i32),
            y: res
                .output
                .origin_y
                .saturating_add((res.output.bitmap.height() / 2) as i32),
        };
        if let Err(err) = MainWindow::center_on_capture(hwnd, center) {
            log_warn!("could not center editor on capture monitor: {err}");
        }
    }
    {
        let mut app = events.borrow_mut();
        app.capture_active = false;
        match result {
            Ok(Some(res)) => {
                log_info!(
                    "opening editor for {}x{} capture",
                    res.output.bitmap.width(),
                    res.output.bitmap.height()
                );
                app.background = false;
                let editor = Editor::new(res.output.bitmap);
                let session = Arc::new(Session::new(
                    Arc::clone(&editor.doc.bitmap),
                    app.settings.destination.clone(),
                ));
                app.session = Some(Arc::clone(&session));
                app.editor = Some(editor);
                app.status("Screenshot captured".into());
                if app.settings.save_policy == SavePolicy::Automatic {
                    app.submit(Job::Original(Arc::clone(&session)));
                }
                if app.settings.automatic_clipboard {
                    let copy = app
                        .editor
                        .as_ref()
                        .map(|editor| Job::Copy(Snapshot::from(&editor.doc)));
                    if let Some(copy) = copy {
                        app.submit(copy);
                    }
                }
                if let Some(gfx) = app.graphics.as_mut() {
                    gfx.reset_editor_image();
                }
            }
            Ok(None) => app.status("Capture cancelled".into()),
            Err(err) => {
                log_error!("selection overlay failed: {err}");
                app.status(format!("Capture error: {err}"));
            }
        }
        // A worker wake-up can arrive during the modal overlay.
        app.drain_exports();
    }
    let mut app = events.borrow_mut();
    if !app.background {
        if let Err(e) = app.show_window() {
            show_error(hwnd, &e.to_string());
        }
        app.render(chrome);
    }
}

fn has_edits(editor: &Editor) -> bool {
    let state = &editor.doc.state;
    let bitmap = &editor.doc.bitmap;
    state.turns != 0
        || state.crop.x != 0
        || state.crop.y != 0
        || state.crop.width != bitmap.width()
        || state.crop.height != bitmap.height()
        || !state.strokes.is_empty()
}

fn final_snapshot_if_edited(editor: &Editor) -> Option<Snapshot> {
    has_edits(editor).then(|| Snapshot::from(&editor.doc))
}

/// Runs the native Win32 application until the message loop exits.
pub fn run() -> Result<i32> {
    let Some(_instance) = InstanceLock::acquire()? else {
        return Ok(0);
    };
    let settings = Settings::load()?;
    let view = Rc::new(RefCell::new(AppView {
        graphics: None,
        editor: None,
        session: None,
        worker: None,
        settings,
        pressed: None,
        size: SizePx::default(),
        dpi: 96,
        minimized: false,
        note: "Screenshots are saved automatically".into(),
        hwnd: HWND::default(),
        theme: Theme::dark(),
        background: true,
        shortcut_status: String::new(),
        hotkeys: None,
        capture_active: false,
    }));
    let config = WindowConfig {
        class_name: "SnippingTool.MainWindow",
        title: "Snipping Tool",
        client_width_dip: 900,
        client_height_dip: 600,
        min_client_width_dip: 620,
        min_client_height_dip: 340,
    };
    let events = Rc::clone(&view);
    let on_event = Box::new(move |event: WindowEvent, chrome: &WindowChrome| {
        if matches!(&event, WindowEvent::Resident(ResidentAction::Settings))
            && crate::settings_ui::activate_existing()
        {
            return;
        }
        // Win32 may synchronously send messages while a window is being shown.
        if events.try_borrow_mut().is_err() {
            if matches!(event, WindowEvent::Resident(_)) {
                crate::platform::activation_log::record(
                    "activation_dispatch_dropped",
                    "reason=application_state_borrowed",
                );
            }
            return;
        }
        match event {
            WindowEvent::CloseRequested => {
                let mut app = events.borrow_mut();
                let _ = app.close_editor();
                return;
            }
            WindowEvent::Resident(ResidentAction::Settings) => {
                crate::platform::activation_log::record(
                    "settings_creation_requested",
                    "source=resident_activation",
                );
                let mut app = events.borrow_mut();
                app.action(Action::Settings);
                app.drain_exports();
                return;
            }
            _ => {}
        }
        let mode = match event {
            WindowEvent::RequestCapture => Some(SelectionMode::Rectangular),
            WindowEvent::Hotkey(id) => shortcuts::hotkey_mode(id),
            _ => None,
        };
        if let Some(mode) = mode {
            capture(&events, mode, chrome);
            return;
        }
        let action = events.borrow_mut().event(event, chrome);
        if let Some(action) = action {
            if action == Action::New {
                capture(&events, SelectionMode::Rectangular, chrome);
            } else {
                events.borrow_mut().action(action);
                events.borrow_mut().drain_exports();
                events.borrow_mut().render(chrome);
            }
        }
    });
    let main_window = MainWindow::create(&config, Some(on_event))?;
    crate::platform::activation_log::record(
        "ipc_server_initialized",
        "endpoint=hidden_window message_loop=starting",
    );
    let bindings = view.borrow().settings.hotkeys;
    let (hotkeys, errors) = Hotkeys::register(main_window.hwnd(), &bindings);
    {
        let mut app = view.borrow_mut();
        app.hwnd = main_window.hwnd();
        app.hotkeys = Some(hotkeys);
        app.size = main_window.client_size_px();
        app.dpi = main_window.dpi();
        app.shortcut_status = if errors.is_empty() {
            "Registered shortcuts are shown in the list. Windows may reserve some keys.".into()
        } else {
            format!("Unavailable: {}", errors.join("; "))
        };
    }
    let exit_code = window::run_message_loop()?;
    view.borrow_mut().hotkeys.take();
    drop(main_window);
    let mut app = view.borrow_mut();
    if let Some(worker) = app.worker.as_mut() {
        worker.shutdown();
    }
    if let Some(graphics) = app.graphics.take() {
        graphics.shutdown();
    }
    Ok(exit_code)
}

fn show_error(hwnd: HWND, text: &str) {
    let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    unsafe {
        MessageBoxW(
            Some(hwnd),
            PCWSTR(wide.as_ptr()),
            windows::core::w!("Snipping Tool"),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_back_to_original_is_not_an_edit_for_auto_save() {
        let mut editor = Editor::new(crate::image::Bitmap::new(2, 3).unwrap());
        assert!(!has_edits(&editor));
        let view = editor.view(640.0, 480.0);
        editor.command(Command::Rotate, view);
        assert!(has_edits(&editor));
        editor.command(Command::Undo, view);
        assert!(!has_edits(&editor));
        assert!(final_snapshot_if_edited(&editor).is_none());
    }
}
