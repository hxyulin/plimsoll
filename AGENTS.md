# Plimsoll

Read [the verification plan](docs/verification.md) before adding a device or driver probe.
Keep the default workspace independent of local checkouts and guest SDKs. Keep firmware
expectations in driver tests. Cite the manual revision and section for each modeled behavior.

Use explicit units for physical quantities and deterministic inputs for time and external events.
Reject unmodeled operations visibly. Report assumptions and skipped checks with the result.

Run focused tests during development. Before handoff run `sh ci/check.sh` and any changed
optional probes. Document commands using plain Cargo. Use Conventional Commits.
