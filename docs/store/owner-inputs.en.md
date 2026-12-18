# Microsoft Store publisher inputs

[简体中文](owner-inputs.md) · [Submission handoff](handoff.en.md)

Fill only what is still unresolved. Existing package identity values are in the [handoff](handoff.en.md#known-values-and-draft-selections); supply updates only if they changed. Keep legal identity details, account IDs, private keys, test group addresses, and tax or payment information in Partner Center or an appropriate private channel, not this public repository.

| Publisher decision or input | Fill in |
| --- | --- |
| Initial submission audience | Public; no private test |
| Markets and listing languages | All eligible markets; bilingual Simplified Chinese and English materials |
| First-release price, trial, and in-app purchases | Free; no limited trial or in-app purchases at launch |
| Public brand, category, and support contact | [Keep the reserved Janus Device Studio name?]; [category]; [confirm the existing email/GitHub support] |
| Age rating | [Publisher to complete and verify IARC answers; no assumed rating] |
| Minimum Windows version and architectures | [Confirm after native tests]; [x64 proposed; Arm64 only after matching native acceptance] |
| Store edition scope | Include Lua Worker and local MCP; MCP remains off by default |
| Data use statement (already confirmed) | GH is for non-personal hardware debugging, not identifiable health data. Confirm again only if the scope changes, and review policy and implementation before submitting. |
| Public availability | Public launch after certification; [specific hold date only if needed] |

The maintainer prepares: the candidate MSIX and build record; bilingual listing and release copy; real bilingual screenshots and certification notes; local test samples; the actual packaged capabilities and license notices; and the Store installation and update acceptance record. Device tests use only synthetic inputs or inputs confirmed not to contain personal information.
