---
name: aw-workspace
description: Use in managed AW workspaces to find project guidance, register completed deliverables in the Outputs sidebar, or send requested Cheers notifications. Skip when an AW hook already supplied current instructions.
---

Run `aw context` from the working directory. If it cannot identify a managed workspace, skip this integration. Run `aw instructions` there for current preferences and output commands. If empty, stop.

Use the identifiers supplied for the current conversation. Never copy another session's IDs or guess a notification target. When session identity is unknown, use `aw output add --title 'Short title' TARGET` from the workspace for finished results. Skip incidental links, private credentials and temporary files. Registering an output never authorizes external publication.
