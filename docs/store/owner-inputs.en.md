# Microsoft Store publisher inputs

[简体中文](owner-inputs.md) · [Submission handoff](handoff.en.md)

Fill only what is still unresolved. Existing package identity values are in the [handoff](handoff.en.md#known-values-and-draft-selections); supply updates only if they changed. Keep legal identity details, account IDs, private keys, test group addresses, and tax or payment information in Partner Center or an appropriate private channel, not this public repository.

| Publisher decision or input | Fill in |
| --- | --- |
| Initial submission audience | [Private audience recommended; approve or choose another] |
| Private test group | [Confirm that the group exists; add members directly in Partner Center] |
| Markets and listing languages | [Markets]; [confirm or adjust Simplified Chinese and English] |
| First-release price, trial, and in-app purchases | [Free, no trial proposed; confirm actual selections] |
| Public brand, category, and support contact | [Keep the reserved Janus Device Studio name?]; [category]; [confirm the existing email/GitHub support] |
| Age rating | [Publisher to complete and verify IARC answers; no assumed rating] |
| Minimum Windows version and architectures | [Confirm after native tests]; [x64 proposed; Arm64 only after matching native acceptance] |
| Store edition scope | [Lua Worker included?]; [connections, protocols, automation, and MCP in the actual package] |
| Data use statement (already confirmed) | GH is for non-personal hardware debugging, not identifiable health data. Confirm again only if the scope changes, and review policy and implementation before submitting. |
| A and B test versions and publication windows | [App/commit/package versions, SHA-256, tested devices and OS]; [separate approval for two private submissions] |
| Public availability | [Separate written approval after the private test, and publication date] |

The maintainer prepares: the candidate MSIX and build record; bilingual listing and release copy; real bilingual screenshots and certification notes; local test samples; the actual packaged capabilities and license notices; and the Store A → B acceptance record. Device tests use only synthetic inputs or inputs confirmed not to contain personal information.
