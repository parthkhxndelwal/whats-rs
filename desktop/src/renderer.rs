//! Choosing the graphics backend: OpenGL (glow) or wgpu (Vulkan/DX12/Metal).
//!
//! Windows defaults to wgpu so drivers whose OpenGL path misdraws the window
//! still paint. Linux and macOS stay on glow for now. The choice can be
//! overridden for a run with `--renderer glow` / `--renderer wgpu`, or
//! persistently by writing `glow` or `wgpu` to the `renderer` file in the
//! profile's state directory. If the selected renderer cannot open a window,
//! the other one is tried in the same process; when that fallback works its
//! choice is saved to the marker so later launches skip the failing renderer.
//! In builds that unwind panics, a panic before the window starts counts as a
//! failed renderer too; release builds abort on panics (profile.release).

use std::cell::Cell;
use std::fmt::Display;
use std::io;
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// The renderer chosen for this process. Reading it defaults to glow until
/// [`activate`] runs, which keeps tests and tools that never create a window
/// on the behaviour they had before wgpu was added.
static WGPU: AtomicBool = AtomicBool::new(false);
/// The renderer that last opened a window in this process. Later windows use
/// it first instead of retrying a renderer that failed on the first one.
static WORKED: Mutex<Option<Choice>> = Mutex::new(None);

const MARKER: &str = "renderer";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Glow,
    Wgpu,
}

impl Choice {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Glow => "glow",
            Self::Wgpu => "wgpu",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "glow" => Some(Self::Glow),
            "wgpu" => Some(Self::Wgpu),
            _ => None,
        }
    }

    pub(crate) fn other(self) -> Self {
        match self {
            Self::Glow => Self::Wgpu,
            Self::Wgpu => Self::Glow,
        }
    }
}

/// Platform default: wgpu on Windows to avoid broken OpenGL drivers, glow
/// elsewhere until wgpu has the same visual parity there.
pub fn default_choice() -> Choice {
    if cfg!(windows) {
        Choice::Wgpu
    } else {
        Choice::Glow
    }
}

/// The choice for this run: CLI first, then the saved `renderer` marker, then
/// the platform default. Unknown CLI values are rejected; an unreadable or
/// unknown marker is ignored with a warning so a corrupt file never prevents
/// starting.
pub fn resolve(cli: Option<&str>, state_dir: &Path) -> Result<Choice, String> {
    if let Some(value) = cli {
        return Choice::parse(value)
            .ok_or_else(|| format!("Unknown renderer '{value}'; use 'glow' or 'wgpu'."));
    }
    let path = state_dir.join(MARKER);
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                if let Some(choice) = Choice::parse(trimmed) {
                    return Ok(choice);
                }
                let shown: String = trimmed.chars().take(40).collect();
                log::warn!(
                    "ignoring unknown renderer in {}: {shown:?}",
                    path.display()
                );
            }
        }
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            log::warn!("could not read renderer marker {}: {error}", path.display());
        }
        Err(_) => {}
    }
    Ok(default_choice())
}

/// Records the renderer for this process before any window is created.
pub fn activate(choice: Choice) {
    WGPU.store(choice == Choice::Wgpu, Ordering::Relaxed);
}

pub fn active() -> Choice {
    if WGPU.load(Ordering::Relaxed) {
        Choice::Wgpu
    } else {
        Choice::Glow
    }
}

pub fn active_wgpu() -> bool {
    WGPU.load(Ordering::Relaxed)
}

/// Saves a working fallback so the next launch does not try the failing
/// renderer again unless the marker or `--renderer` says otherwise.
fn save_marker(state_dir: &Path, choice: Choice) -> io::Result<()> {
    std::fs::write(
        state_dir.join(MARKER),
        format!("{}\n", choice.as_str()),
    )
}

fn remembered() -> Option<Choice> {
    *WORKED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The renderers to try for one window: the one that already worked in this
/// process, or the chosen renderer followed by the other one.
fn renderer_order(initial: Choice, remembered: Option<Choice>) -> Vec<Choice> {
    match remembered {
        Some(choice) => vec![choice],
        None => vec![initial, initial.other()],
    }
}

/// The eframe wgpu settings: Vulkan and DX12 on Windows (so DirectX 12 is
/// available if Vulkan is not), Vulkan on Linux, Metal on macOS. An explicit
/// `WGPU_BACKEND` environment variable still wins, as wgpu's own users expect.
pub fn wgpu_options() -> eframe::egui_wgpu::WgpuConfiguration {
    use eframe::egui_wgpu::{SurfaceConfig, WgpuConfiguration, WgpuSetup, WgpuSetupCreateNew};
    use eframe::wgpu;

    let mut setup = WgpuSetupCreateNew::without_display_handle();
    setup.instance_descriptor.backends = wgpu::Backends::from_env().unwrap_or_else(|| {
        if cfg!(windows) {
            wgpu::Backends::VULKAN | wgpu::Backends::DX12
        } else if cfg!(target_os = "macos") {
            wgpu::Backends::METAL
        } else {
            wgpu::Backends::VULKAN
        }
    });
    WgpuConfiguration {
        surface: SurfaceConfig::LOW_LATENCY,
        wgpu_setup: WgpuSetup::CreateNew(setup),
        ..Default::default()
    }
}

/// A renderer panic before the window started, wrapped so the startup error
/// dialog still recognizes it as a graphics failure.
#[derive(Debug)]
struct RendererPanic(String);

impl Display for RendererPanic {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "the renderer failed while opening the window: {}",
            self.0
        )
    }
}

impl std::error::Error for RendererPanic {}

/// One renderer attempt's failure: an eframe error, or a panic before the app
/// creator ran (in builds that unwind panics; release builds abort).
#[derive(Debug)]
enum AttemptError {
    Error(eframe::Error),
    Panicked(String),
}

impl Display for AttemptError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Error(error) => error.fmt(formatter),
            Self::Panicked(text) => {
                write!(
                    formatter,
                    "the renderer failed while opening the window: {text}"
                )
            }
        }
    }
}

impl AttemptError {
    fn is_graphics(&self) -> bool {
        match self {
            Self::Error(error) => is_graphics_failure(error),
            Self::Panicked(_) => true,
        }
    }
}

impl From<AttemptError> for eframe::Error {
    fn from(error: AttemptError) -> Self {
        match error {
            AttemptError::Error(error) => error,
            AttemptError::Panicked(text) => {
                Self::AppCreation(Box::new(RendererPanic(text)))
            }
        }
    }
}

/// Whether eframe stopped because the graphics driver could not open or draw
/// the window with any renderer: no pixel format, context, adapter or surface
/// only. A panic from a renderer before the window started is classified the
/// same way. Other startup errors (directories, logging, a busy profile) must
/// not trigger a renderer retry.
pub fn is_graphics_failure(error: &eframe::Error) -> bool {
    match error {
        eframe::Error::Wgpu(_)
        | eframe::Error::Glutin(_)
        | eframe::Error::NoGlutinConfigs(..)
        | eframe::Error::OpenGL(_) => true,
        eframe::Error::AppCreation(error) => error.downcast_ref::<RendererPanic>().is_some(),
        _ => false,
    }
}

fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|text| (*text).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic without a message".to_owned())
}

/// Tries each renderer in `order` until one opens and finishes a window.
/// Another renderer is tried only when the window never started and the
/// error says the graphics driver could not open it.
fn try_renderers<E: Display>(
    order: &[Choice],
    mut open: impl FnMut(Choice) -> (Result<(), E>, bool),
    is_graphics: impl Fn(&E) -> bool,
) -> Result<Choice, E> {
    let mut renderers = order.iter().peekable();
    while let Some(&renderer) = renderers.next() {
        let (result, started) = open(renderer);
        let Err(error) = result else {
            return Ok(renderer);
        };
        let graphics = !started && is_graphics(&error);
        match renderers.peek() {
            Some(next) if graphics => {
                log::warn!(
                    "{} renderer cannot draw the window ({error}); trying {}",
                    renderer.as_str(),
                    next.as_str()
                );
            }
            _ => return Err(error),
        }
    }
    unreachable!("there is always at least one renderer to try")
}

/// Runs `eframe::run_native` for the chosen renderer, retrying once with the
/// other renderer if the window could not be created. Options and the app
/// creator are rebuilt for each attempt; the app stays in its shell lease
/// until a window actually opens.
pub fn run_native<'app>(
    initial: Choice,
    state_dir: &Path,
    mut options: impl FnMut(Choice) -> eframe::NativeOptions,
    mut app_creator: impl FnMut(Choice) -> eframe::AppCreator<'app>,
) -> eframe::Result {
    let order = renderer_order(initial, remembered());
    try_renderers(
        &order,
        |choice| {
            activate(choice);
            let started = Rc::new(Cell::new(false));
            let creator = app_creator(choice);
            let flag = Rc::clone(&started);
            let marker_dir = state_dir.to_path_buf();
            let creator: eframe::AppCreator<'app> = Box::new(move |cc| {
                flag.set(true);
                *WORKED
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(choice);
                if choice != initial
                    && let Err(error) = save_marker(&marker_dir, choice)
                {
                    log::warn!(
                        "could not save renderer marker {}: {error}",
                        marker_dir.join(MARKER).display()
                    );
                }
                creator(cc)
            });
            let mut native = options(choice);
            native.renderer = match choice {
                Choice::Glow => eframe::Renderer::Glow,
                Choice::Wgpu => eframe::Renderer::Wgpu,
            };
            // wgpu can panic when its surface cannot be configured, which is
            // one more renderer that cannot draw when no window started yet.
            // Release builds abort on panics (profile.release); this catch
            // only serves builds that unwind.
            let outcome =
                std::panic::catch_unwind(AssertUnwindSafe(|| {
                    eframe::run_native(crate::APP_NAME, native, creator)
                }));
            match outcome {
                Ok(result) => (result.map_err(AttemptError::Error), started.get()),
                Err(payload) if !started.get() => {
                    (Err(AttemptError::Panicked(panic_text(&*payload))), false)
                }
                Err(payload) => std::panic::resume_unwind(payload),
            }
        },
        |error| error.is_graphics(),
    )
    .map(|_| ())
    .map_err(eframe::Error::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_names_accept_the_two_renderers_and_reject_junk() {
        assert_eq!(Choice::parse("glow"), Some(Choice::Glow));
        assert_eq!(Choice::parse(" wgpu "), Some(Choice::Wgpu));
        assert_eq!(Choice::parse("WGPU"), Some(Choice::Wgpu));
        assert_eq!(Choice::parse("opengl"), None);
        assert_eq!(Choice::parse("vulkan"), None);
        assert_eq!(Choice::parse("metal"), None);
        assert!(resolve(Some("metal"), Path::new(".")).is_err());
    }

    #[test]
    fn saved_marker_overrides_default_but_cli_overrides_marker() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(MARKER), "glow\n").unwrap();
        assert_eq!(resolve(None, dir.path()).unwrap(), Choice::Glow);
        assert_eq!(resolve(Some("wgpu"), dir.path()).unwrap(), Choice::Wgpu);
        std::fs::write(dir.path().join(MARKER), "\u{feff}wgpu\r\n").unwrap();
        assert_eq!(resolve(None, dir.path()).unwrap(), Choice::Wgpu);
        std::fs::write(dir.path().join(MARKER), "nonsense").unwrap();
        assert_eq!(resolve(None, dir.path()).unwrap(), default_choice());
        std::fs::write(dir.path().join(MARKER), "").unwrap();
        assert_eq!(resolve(None, dir.path()).unwrap(), default_choice());
        let unreadable = tempfile::tempdir().unwrap();
        std::fs::create_dir(unreadable.path().join(MARKER)).unwrap();
        assert_eq!(resolve(None, unreadable.path()).unwrap(), default_choice());
    }

    #[test]
    fn order_tries_the_other_renderer_once_and_remembers_the_one_that_worked() {
        assert_eq!(
            renderer_order(Choice::Wgpu, None),
            [Choice::Wgpu, Choice::Glow]
        );
        assert_eq!(
            renderer_order(Choice::Glow, None),
            [Choice::Glow, Choice::Wgpu]
        );
        assert_eq!(
            renderer_order(Choice::Wgpu, Some(Choice::Glow)),
            [Choice::Glow]
        );
    }

    #[test]
    fn fallback_retries_only_a_graphics_failure_before_the_window_started() {
        let mut tried = Vec::new();
        let worked = try_renderers(
            &[Choice::Wgpu, Choice::Glow],
            |choice| {
                tried.push(choice);
                match choice {
                    Choice::Wgpu => (Err("no surface"), false),
                    Choice::Glow => (Ok(()), true),
                }
            },
            |error| *error == "no surface",
        );
        assert_eq!(worked, Ok(Choice::Glow));
        assert_eq!(tried, [Choice::Wgpu, Choice::Glow]);

        let mut tried = Vec::new();
        let failed = try_renderers(
            &[Choice::Wgpu, Choice::Glow],
            |choice| {
                tried.push(choice);
                (Err("not the driver"), false)
            },
            |error| *error == "no surface",
        );
        assert_eq!(failed, Err("not the driver"));
        assert_eq!(tried, [Choice::Wgpu]);

        let mut tried = Vec::new();
        let failed = try_renderers(
            &[Choice::Wgpu, Choice::Glow],
            |choice| {
                tried.push(choice);
                (Err("no surface"), true)
            },
            |error| *error == "no surface",
        );
        assert_eq!(failed, Err("no surface"));
        assert_eq!(tried, [Choice::Wgpu]);
    }

    #[test]
    fn a_saved_fallback_is_read_on_the_next_launch() {
        let dir = tempfile::tempdir().unwrap();
        save_marker(dir.path(), Choice::Glow).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join(MARKER)).unwrap(),
            "glow\n"
        );
        assert_eq!(resolve(None, dir.path()).unwrap(), Choice::Glow);
    }

    #[test]
    fn wgpu_failures_count_as_graphics_failures() {
        let error = eframe::Error::Wgpu(
            eframe::egui_wgpu::WgpuError::NoSurfaceFormatsAvailable,
        );
        assert!(is_graphics_failure(&error));
        assert!(!is_graphics_failure(&eframe::Error::AppCreation(
            "not graphics".into()
        )));
    }

    #[test]
    fn a_panic_before_the_window_started_is_a_graphics_failure() {
        let attempt = AttemptError::Panicked("surface failed".into());
        assert!(attempt.is_graphics());
        let error: eframe::Error = attempt.into();
        assert!(is_graphics_failure(&error));
        assert!(error.to_string().contains("surface failed"));
    }

    #[test]
    fn wgpu_backend_mask_covers_the_platforms_backends() {
        let options = wgpu_options();
        let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = options.wgpu_setup else {
            panic!("new wgpu setup expected");
        };
        let backends = setup.instance_descriptor.backends;
        if std::env::var_os("WGPU_BACKEND").is_none() {
            if cfg!(windows) {
                assert!(backends.contains(eframe::wgpu::Backends::VULKAN));
                assert!(backends.contains(eframe::wgpu::Backends::DX12));
            } else if cfg!(target_os = "macos") {
                assert_eq!(backends, eframe::wgpu::Backends::METAL);
            } else {
                assert_eq!(backends, eframe::wgpu::Backends::VULKAN);
            }
        }
    }
}
