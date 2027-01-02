# Screenshots

These pictures come from the desktop app's offline demo: made-up chats, no account and no network. The pictures in them are CC0 or public domain, listed in [the demo's sources](../../desktop/assets/demo/SOURCES.md).

To take them again from `desktop/`:

```powershell
$env:DAK_DATA = "$env:TEMP\whats-rs-shots"
cargo build --locked --features demo --bin whats-rs
$shots = [ordered]@{ 'chat-dark' = 'chat'; 'chat-light' = 'chat,light'; 'search' = 'search'; 'updates-muted' = 'updates-muted' }
foreach ($name in $shots.Keys) {
    .\target\debug\whats-rs.exe --demo --demo-titlebar --demo-page $shots[$name] --demo-size 1300x780 --demo-shot "..\docs\screenshots\$name.png"
}
```

Never add a screenshot of a real chat, contact, phone number or QR code.
