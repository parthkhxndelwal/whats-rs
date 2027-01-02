---
title:
---

## App

### Fixes
- **Chat list pictures:** Profile pictures for all chats now load in the background with paced requests, transient failures retry with backoff, pictures stay cached longer, and they are requested again after reconnecting instead of only loading the chat that was opened.
- **Startup syncing:** The initial connecting view now says Syncing with a circular loader, shown in the title bar while the app connects and catches up.
- **Shared contacts:** A message that shares several contacts names the first and how many others there are, and View all lists everyone, each with Message and Add contact.
