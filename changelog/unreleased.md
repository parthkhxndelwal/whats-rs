---
title:
---

## App

### Improvements
- **Windows graphics renderer:** Windows now draws with Vulkan or DirectX 12 by default and switches to OpenGL if that renderer cannot open a window, so graphics drivers whose OpenGL drew a blank window can show the app. Run with --renderer glow or --renderer wgpu to choose.
