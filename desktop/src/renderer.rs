//! Choosing the graphics backend: OpenGL (glow) or wgpu (Vulkan/DX12/Metal).
//!
//! Windows defaults to wgpu so drivers whose OpenGL path misdraws the window
//! still paint. The choice can be overridden for a run with
//! `--renderer glow` / `--renderer wgpu`, or persistently by writing `glow` or
//! `wgpu` to the `renderer` file in the profile's state directory. If a
//! renderer cannot create its window, the process is relaunched once with the
//! other one.

use std::ffi::OsString;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// The renderer chosen for this process. Reading it defaults to glow until
/// [`activate`] runs, which keeps tests and tools that never create a window
/// on the behaviour they had before wgpu was added.
static WGPU: AtomicBool = AtomicBool::new(false);
static CHOSEN: AtomicBool = AtomicBool::new(false);

const MARKER: &str = "renderer";
const RETRY_ENV: &str = "WHATS_RS_RENDERER_RETRY";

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
            "glow" | "opengl" | "gl" => Some(Self::Glow),
            "wgpu" | "vulkan" | "vk" => Some(Self::Wgpu),
            _ => None,
        }
    }

    fn other(self) -> Self {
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
        return Choice::parse(value).ok_or_else(|| {
            format!("Unknown renderer '{value}'; use 'glow' or 'wgpu' (Vulkan).")
        });
    }
    if let Ok(text) = std::fs::read_to_string(state_dir.join(MARKER)) {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            if let Some(choice) = Choice::parse(trimmed) {
                return Ok(choice);
            }
            log::warn!("ignoring unknown renderer in {}: {trimmed:?}", state_dir.join(MARKER).display());
        }
    }
    Ok(default_choice())
}

/// Records the renderer for this process before any window is created.
pub fn activate(choice: Choice) {
    WGPU.store(choice == Choice::Wgpu, Ordering::Relaxed);
    CHOSEN.store(true, Ordering::Relaxed);
}

/// Whether a renderer has been chosen in this process.
pub fn chosen() -> bool {
    CHOSEN.load(Ordering::Relaxed)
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

/// Whether eframe failed before it could create or use a window because of the
/// chosen graphics backend. Other startup errors (directories, logging, a
/// busy profile) must not trigger a renderer retry.
pub fn is_renderer_failure(error: &eframe::Error) -> bool {
    matches!(
        error,
        eframe::Error::Wgpu(_)
            | eframe::Error::Glutin(_)
            | eframe::Error::NoGlutinConfigs(..)
            | eframe::Error::OpenGL(_)
    )
}

/// If this launch failed in the renderer and has not already retried, starts
/// the same command line once with the other renderer. Returns true when a
/// retry was launched, so the caller exits quietly instead of showing the
/// startup failure dialog for the first renderer.
pub fn relaunch_on_other(error: &eframe::Error) -> bool {
    if !chosen() || !is_renderer_failure(error) || std::env::var_os(RETRY_ENV).is_some() {
        return false;
    }
    let current = active();
    let next = current.other();
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let args = retry_args(std::env::args_os().skip(1), next);
    log::warn!(
        "{} renderer failed; relaunching with {} ({error})",
        current.as_str(),
        next.as_str()
    );
    match std::process::Command::new(exe)
        .args(&args)
        .env(RETRY_ENV, "1")
        .spawn()
    {
        Ok(_) => true,
        Err(spawn_error) => {
            log::warn!("could not relaunch with {}: {spawn_error}", next.as_str());
            false
        }
    }
}

/// The command line for a fallback launch: remove an earlier `--renderer`
/// option (both `--renderer X` and `--renderer=X`) and append the new one.
pub fn retry_args(
    args: impl IntoIterator<Item = OsString>,
    next: Choice,
) -> Vec<OsString> {
    let mut out = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy();
        if text == "--renderer" {
            let _ = args.next();
            continue;
        }
        if text.starts_with("--renderer=") {
            continue;
        }
        out.push(arg);
    }
    out.push(OsString::from("--renderer"));
    out.push(OsString::from(next.as_str()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_names_accept_both_spellings_and_reject_junk() {
        assert_eq!(Choice::parse("glow"), Some(Choice::Glow));
        assert_eq!(Choice::parse("opengl"), Some(Choice::Glow));
        assert_eq!(Choice::parse(" wgpu "), Some(Choice::Wgpu));
        assert_eq!(Choice::parse("Vulkan"), Some(Choice::Wgpu));
        assert_eq!(Choice::parse("metal"), None);
        assert!(resolve(Some("metal"), Path::new(".")).is_err());
    }

    #[test]
    fn saved_marker_overrides_default_but_cli_overrides_marker() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(MARKER), "glow\n").unwrap();
        assert_eq!(resolve(None, dir.path()).unwrap(), Choice::Glow);
        assert_eq!(resolve(Some("wgpu"), dir.path()).unwrap(), Choice::Wgpu);
        std::fs::write(dir.path().join(MARKER), "nonsense").unwrap();
        assert_eq!(resolve(None, dir.path()).unwrap(), default_choice());
    }

    #[test]
    fn retry_args_replace_an_existing_renderer_and_keep_the_rest() {
        let args = ["--start-hidden", "--renderer", "wgpu", "--verbose", "123"]
            .into_iter()
            .map(OsString::from)
            .collect::<Vec<_>>();
        assert_eq!(
            retry_args(args.clone(), Choice::Glow),
            vec![
                OsString::from("--start-hidden"),
                OsString::from("--verbose"),
                OsString::from("123"),
                OsString::from("--renderer"),
                OsString::from("glow"),
            ]
        );
        let inline = ["--renderer=glow", "123"]
            .into_iter()
            .map(OsString::from)
            .collect::<Vec<_>>();
        assert_eq!(
            retry_args(inline, Choice::Wgpu),
            vec![
                OsString::from("123"),
                OsString::from("--renderer"),
                OsString::from("wgpu"),
            ]
        );
    }

    #[test]
    fn wgpu_backend_mask_is_non_empty() {
        let options = wgpu_options();
        let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = options.wgpu_setup else {
            panic!("new wgpu setup expected");
        };
        assert!(!setup.instance_descriptor.backends.is_empty());
    }
}
