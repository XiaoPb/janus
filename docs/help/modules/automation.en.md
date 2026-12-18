# Automation and command library

## Open and use

Connect first, then open Automation from a session or the Toolbox. Choose the device and TX/RX route before setting up periodic sending, commands and sequences, auto-reply, or Lua. Preview command bytes or test a rule before running it. Use the Lua help button for script documentation.

## Things to know

Selecting another device does not retarget a running task. Libraries live in scripts/ under the storage root. Bundled files neither overwrite same-name files nor start automatically. Lua needs a matching optional worker.

![Timers, sequences, and replies screen](../images/automation.jpg)
