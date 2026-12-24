# Workspace and shortcuts

## Open and use

1. Start from Home with Serial, Bluetooth, TCP, MQTT, or Charts. The main rail also opens Device Protocols, Charts, and Toolbox. Tools open in their own tabs; a connected device opens a session.
2. Each module has its own entry and tabs. Select a tab to revisit a session or tool; leaving it does not disconnect it or pause recording. Check the session and its status bar for the real connection, recording, and traffic state.
3. The main title bar switches language and theme. Builds with the title bar shortcut have an **Open help** icon. The offline manual is also under **Settings → About & updates → Open help**.

![Workspace and shortcuts screen](../images/workspace.jpg)

*Use home shortcuts, the sidebar, and title-bar search to navigate; switch open sessions via tabs.*

![Standalone help window](../images/help-reader.jpg)

*The help window organizes modules in the left navigation and section anchors on the right.*

## Things to know

UDP and TCP use the same network module and tab navigation. A UDP bind is not a TCP connection; inspect the actual local endpoint, datagram count and peer in its tab. Use JCAP to preserve the raw UDP packet boundaries. The Modbus RTU/TCP tool in Device Protocols claims the exact selected existing session; navigation does not release it. Release a healthy claim explicitly or disconnect. A local manual write preview is invalidated on navigation; agent write tickets are independently reviewed in the main shell and expire. The manual simulator runs until stopped or exit; an owned agent simulator also stops on authorization/run termination.

Recently used device and CSV shortcuts are saved locally across restarts. A device shortcut focuses its open tab or takes you to the module if the connection has closed; it never reconnects. A CSV opens only when you select its shortcut. To free a port, stop a hardware action, or finish a recording, explicitly stop or disconnect it in the session instead of only changing pages.

During high-rate traffic, the interface coalesces ordinary visual refreshes and processes queued events in slices; connection and closing transitions retain their event order. Display refresh rate is not receive rate or a data-integrity measurement. Session history still trims at its configured limit; enable recording for full history and check its recording status.

## Search, switch, and detach

When the main rail is collapsed, hover over a navigation or Settings icon for its localized tooltip. Expanding the rail is not necessary.

- **Global search:** Click the centered search box or press Ctrl+K. Find modules, open tabs, and tools by name. Try MQTT or CSV, move through the results with Up/Down, press Enter to open, and Esc to close. Ctrl+F in a device session searches that session's traffic log, not modules or other sessions.
- **Tab navigation:** Ctrl+Tab and Ctrl+Shift+Tab cycle to the next and previous tabs in the current module. With focus on the tab strip, use Left/Right for tab focus. Ctrl+F4 closes the selected closable tab, not a pinned entry. Esc dismisses foreground search or dialogs; finish IME composition first if candidates are open.
- **Detached windows:** Drag a detachable tab outside the strip past the drag threshold and release. Horizontal movement inside the strip does not detach it. A detached chart still uses the same charts and data. Close its window to return the tab to the main window, not create a copy. Closing the main window closes the detached windows too.
- **Sidebars:** Use the main rail button or drag its boundary to collapse or expand it. The device session sidebar is separate. Manual changes do not overwrite defaults; use **Settings → Appearance** to change how the application or a new session opens.

### Operation notifications

Operation failures, warnings, completion messages and application updates use the same bottom-right notification component as TCP. Diagnostic incidents are deduplicated and are not repeatedly emitted while drawing a page. Field validation, persistent connection status, recording/transaction results, safety confirmations and raw device logs remain in their appropriate views. Notifications do not bring a tray-hidden window to the foreground.

## Common questions

| Symptom | What to do |
| --- | --- |
| A tool or session is missing from Home | Find it in its own module or global search. Home is not a complete tab list. |
| A tab is hidden but the device keeps working | Check the module, tab overflow, and detached windows before opening a duplicate connection. |
| Enter does not add a line in the send box | Ordinary sessions use Enter to send and Shift+Enter for a newline. An active IME handles Enter while composing; VT100 mode handles terminal keys separately. |
| A compact rail only shows icons | Expand the rail, use global search, or hover for control names. |
