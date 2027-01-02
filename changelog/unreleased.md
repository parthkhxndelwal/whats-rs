---
title:
---

## App

### Fixes
- **Chat list pictures:** Profile pictures for all chats now load in the background with paced requests and retries, stay cached longer, and are retried after reconnecting instead of only loading the chat that was opened.
- **Startup syncing:** The initial connecting view now says Syncing with a circular loader, shown in the title bar while the app connects and catches up.
