---
title:
---

## App

### Improvements
- **Windows graphics renderer:** Windows now draws with Vulkan or DirectX 12 by default and falls back to OpenGL if that renderer cannot open its window, saving the working choice for later launches, so graphics drivers whose OpenGL drew a blank window can show the app. Run with --renderer glow or --renderer wgpu to choose.
