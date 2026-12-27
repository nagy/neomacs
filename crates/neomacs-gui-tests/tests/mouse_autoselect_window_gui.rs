#![expect(clippy::disallowed_methods, reason = "test scratch under tempdir")]
#![cfg(target_os = "linux")]
//! `mouse-autoselect-window` must switch windows on real X11 pointer motion
//! and on EXWM's synthetic core `MotionNotify` events.
//!
//! The fixture creates two side-by-side windows and reports the selected
//! window. The driver first moves the real pointer across the split, then
//! sends `XSendEvent` core motion like `exwm-input--on-EnterNotify` does.

use neomacs_gui_tests::{
    DisplayHarness, GuiBackend, GuiRunOptions, GuiScenario, GuiTestPlan, HangCap,
    ProcessGuiCommandRunner,
};
use serde_json::Value;
use std::{ffi::CString, fs, path::Path, process::Command, thread, time::Duration};
use x11_dl::xlib;

const FIXTURE: &str = "crates/neomacs-gui-tests/fixtures/mouse-autoselect-window-gui.el";
const CONTROL_ENV: &str = "NEOMACS_GUI_AUTOSELECT_CONTROL";

#[test]
fn mouse_autoselect_window_switches_on_pointer_motion_and_synthetic_x11_motion() {
    if neomacs_gui_tests::active_backend() != GuiBackend::LinuxX11 {
        eprintln!("mouse autoselect GUI test requires NEOMACS_GUI_TEST_BACKEND=x11");
        return;
    }
    let root = neomacs_infra::workspace_root();
    let artifacts = neomacs_test_env::TestScratchDir::new("gui-mouse-autoselect-window")
        .expect("create owned GUI scratch");
    let session = DisplayHarness::Xvfb
        .start_session(&artifacts)
        .expect("isolated headless X11 display");
    wait_for_x11(session.env()).expect("X11 client connection");
    set_process_xauthority(session.env());
    let binary = neomacs_test_env::neomacs_binary_path(&root);
    let mut plan = GuiTestPlan::new(
        GuiBackend::LinuxX11,
        &root,
        &artifacts,
        GuiScenario::new("mouse-autoselect-window", root.join(FIXTURE)),
    )
    .with_program(binary)
    .with_env(CONTROL_ENV, artifacts.display().to_string());
    for (key, value) in session.env() {
        plan = plan.with_env(key, value);
    }

    let (run, observation) = thread::scope(|scope| {
        let run = scope.spawn(|| {
            plan.run_with(
                &mut ProcessGuiCommandRunner,
                GuiRunOptions::with_timeout(Duration::from_secs(45)),
            )
        });
        let observation =
            exercise_mouse_autoselect(&artifacts, session.env(), || run.is_finished());
        fs::write(artifacts.join("stop"), "stop").expect("stop autoselect fixture");
        (run.join().expect("GUI runner thread"), observation)
    });
    let run = run.expect("mouse autoselect GUI artifacts");
    assert!(
        observation.is_ok(),
        "{observation:?}; artifacts: {}\n{}",
        artifacts.display(),
        format_run_diagnostics(&run)
    );
    assert!(!run.timed_out, "{run:#?}");
    assert_eq!(run.exit_code, Some(0), "{run:#?}");
}

fn format_run_diagnostics(run: &neomacs_gui_tests::GuiRunResult) -> String {
    let tail = |path: &Path| -> String {
        match fs::read_to_string(path) {
            Ok(text) => {
                let lines: Vec<&str> = text.lines().collect();
                let start = lines.len().saturating_sub(30);
                lines[start..].join("\n")
            }
            Err(err) => format!("<unreadable {}: {err}>", path.display()),
        }
    };
    format!(
        "run: exit_code={:?} timed_out={} status={:?}\n--- stderr tail ---\n{}\n--- stdout tail ---\n{}",
        run.exit_code,
        run.timed_out,
        run.status,
        tail(&run.artifacts.stderr),
        tail(&run.artifacts.stdout),
    )
}

fn exercise_mouse_autoselect(
    artifacts: &Path,
    env: &[(String, String)],
    finished: impl Fn() -> bool,
) -> Result<(), String> {
    let ready = wait_for_state(artifacts, None, &finished)?;
    let pid = ready["pid"]
        .as_u64()
        .ok_or("fixture did not report its PID")?
        .to_string();
    let width = ready["width"]
        .as_i64()
        .ok_or("fixture did not report width")?;
    let height = ready["height"]
        .as_i64()
        .ok_or("fixture did not report height")?;
    let left_x = (width / 4).max(10) as i32;
    let right_x = (width * 3 / 4)
        .max(i64::from(left_x) + 10)
        .min(width - 10)
        .max(i64::from(left_x) + 10) as i32;
    let y = (height / 2).max(10) as i32;

    let window = wait_for_window(env, &pid, &finished)?;
    focus_window(env, &window)?;
    xdotool(
        env,
        &[
            "mousemove",
            "--window",
            &window,
            &left_x.to_string(),
            &y.to_string(),
        ],
    )?;
    wait_for_state(artifacts, Some("*LEFT*"), &finished)?;
    xdotool(
        env,
        &[
            "mousemove",
            "--window",
            &window,
            &right_x.to_string(),
            &y.to_string(),
        ],
    )?;
    wait_for_state(artifacts, Some("*RIGHT*"), &finished)?;
    xdotool(
        env,
        &[
            "mousemove",
            "--window",
            &window,
            &left_x.to_string(),
            &y.to_string(),
        ],
    )?;
    wait_for_state(artifacts, Some("*LEFT*"), &finished)?;

    let display = env
        .iter()
        .find(|(key, _)| key == "DISPLAY")
        .map(|(_, value)| value.as_str())
        .ok_or("DISPLAY missing from session env")?;
    send_synthetic_motion(display, &window, right_x, y)?;
    wait_for_state(artifacts, Some("*RIGHT*"), &finished)?;
    send_synthetic_motion(display, &window, left_x, y)?;
    wait_for_state(artifacts, Some("*LEFT*"), &finished)?;
    Ok(())
}

fn wait_for_state(
    artifacts: &Path,
    expected: Option<&str>,
    finished: &impl Fn() -> bool,
) -> Result<Value, String> {
    let path = artifacts.join("state.json");
    let cap = HangCap::new(Duration::from_secs(15));
    let mut last = Value::Null;
    loop {
        if let Ok(bytes) = fs::read(&path)
            && let Ok(state) = serde_json::from_slice::<Value>(&bytes)
        {
            last = state.clone();
            if state["ready"] == true
                && expected.is_none_or(|expected| state["selected"] == expected)
            {
                return Ok(state);
            }
        }
        if finished() || cap.is_expired() {
            return Err(format!(
                "timed out waiting for state expected={expected:?}; last state {last}"
            ));
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn wait_for_window(
    env: &[(String, String)],
    pid: &str,
    finished: &impl Fn() -> bool,
) -> Result<String, String> {
    let cap = HangCap::new(Duration::from_secs(12));
    loop {
        if let Ok(output) = xdotool_output(env, &["search", "--onlyvisible", "--pid", pid])
            && let Some(window) = String::from_utf8_lossy(&output.stdout)
                .lines()
                .find(|line| !line.is_empty())
        {
            return Ok(window.to_owned());
        }
        if finished() || cap.is_expired() {
            return Err("viewable editor window did not appear".to_owned());
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn set_process_xauthority(session_env: &[(String, String)]) {
    // SAFETY: nextest runs each test in its own process; set XAUTHORITY before
    // spawning helper threads so XOpenDisplay authenticates to this private Xvfb.
    unsafe {
        match session_env.iter().find(|(k, _)| k == "XAUTHORITY") {
            Some((_, val)) => std::env::set_var("XAUTHORITY", val),
            None => std::env::remove_var("XAUTHORITY"),
        }
    }
}

fn wait_for_x11(env: &[(String, String)]) -> Result<(), String> {
    let cap = HangCap::new(Duration::from_secs(5));
    loop {
        match xdotool_output(env, &["getdisplaygeometry"]) {
            Ok(_) => return Ok(()),
            Err(error) if cap.is_expired() => return Err(error),
            Err(_) => thread::sleep(Duration::from_millis(20)),
        }
    }
}

fn focus_window(env: &[(String, String)], window: &str) -> Result<(), String> {
    xdotool(env, &["windowfocus", "--sync", window]).map(|_| ())
}

fn xdotool_output(env: &[(String, String)], args: &[&str]) -> Result<std::process::Output, String> {
    Command::new("xdotool")
        .args(args)
        .envs(
            env.iter()
                .map(|(key, value)| (key.as_str(), value.as_str())),
        )
        .output()
        .map_err(|error| format!("xdotool {args:?}: {error}"))
}

fn xdotool(env: &[(String, String)], args: &[&str]) -> Result<String, String> {
    let output = xdotool_output(env, args)?;
    if !output.status.success() {
        return Err(format!(
            "xdotool {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn send_synthetic_motion(display_name: &str, window: &str, x: i32, y: i32) -> Result<(), String> {
    let window: u64 = window
        .trim()
        .parse()
        .map_err(|error| format!("invalid window id {window:?}: {error}"))?;
    let display_c = CString::new(display_name).map_err(|error| error.to_string())?;
    let xlib = xlib::Xlib::open().map_err(|error| format!("open Xlib: {error}"))?;
    // SAFETY: kept to one short-lived Display on this thread.
    unsafe {
        let dpy = (xlib.XOpenDisplay)(display_c.as_ptr());
        if dpy.is_null() {
            return Err(format!("XOpenDisplay({display_name}) failed"));
        }
        let root = (xlib.XDefaultRootWindow)(dpy);
        let mut event = xlib::XEvent {
            motion: xlib::XMotionEvent {
                type_: xlib::MotionNotify,
                serial: 0,
                send_event: xlib::True,
                display: dpy,
                window: window as xlib::Window,
                root,
                subwindow: 0,
                time: 0,
                x,
                y,
                x_root: x,
                y_root: y,
                state: 0,
                is_hint: 0,
                same_screen: xlib::True,
            },
        };
        let sent = (xlib.XSendEvent)(dpy, window as xlib::Window, 0, 0, &mut event);
        (xlib.XSync)(dpy, xlib::False);
        (xlib.XCloseDisplay)(dpy);
        if sent == 0 {
            return Err(format!("XSendEvent to window {window} failed"));
        }
    }
    Ok(())
}
