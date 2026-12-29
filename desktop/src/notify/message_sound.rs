//! Play the system alert without posting a notification. The app
//! uses this only when there is no banner to provide the sound.
pub fn play() {
    #[cfg(windows)]
    {
        use windows::Win32::Media::Audio::{PlaySoundW, SND_ALIAS, SND_ASYNC, SND_SYSTEM};
        // SAFETY: the alias is a static, null-terminated string, valid even
        // after asynchronous playback returns to the caller.
        unsafe {
            let _ = PlaySoundW(
                windows::core::w!("Notification.Default"),
                None,
                SND_ALIAS | SND_ASYNC | SND_SYSTEM,
            );
        }
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let _ = std::thread::Builder::new()
        .name("message-sound".into())
        .spawn(|| {
            #[cfg(target_os = "linux")]
            let _ = std::process::Command::new("paplay")
                .arg("/usr/share/sounds/freedesktop/stereo/message-new-instant.oga")
                .status();
            #[cfg(target_os = "macos")]
            let _ = std::process::Command::new("osascript")
                .args(["-e", "beep"])
                .status();
        });
}
