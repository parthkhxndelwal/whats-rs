---
title:
---

## App

### New
- **Muted updates:** Right-click a contact in Updates to mute or unmute their statuses on this computer. Each account keeps its own list, separate from chat notifications.

### Improvements
- **Windows graphics renderer:** Windows now draws with Vulkan or DirectX 12 by default and falls back to OpenGL if that renderer cannot open its window, saving the working choice for later launches, so graphics drivers whose OpenGL drew a blank window can show the app. Run with --renderer glow or --renderer wgpu to choose.
- **Lower bridge memory use:** The bridge creates WhatsApp message definitions only when first used and keeps its bundle ASCII so Node.js stores strings in one byte per character.

### Fixes
- **Chat list pictures:** Profile pictures for all chats now load in the background with paced requests, transient failures retry with backoff, pictures stay cached longer, and they are requested again after reconnecting instead of only loading the chat that was opened.
- **Startup syncing:** The initial connecting view now says Syncing with a circular loader, shown in the title bar while the app connects and catches up.
- **Shared contacts:** A message that shares several contacts names the first and how many others there are, and View all lists everyone, each with Message and Add contact.
