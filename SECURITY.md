# Security Policy

## Supported versions

| Version | Supported |
|---|---|
| 0.3.x | ✅ |

## Reporting a vulnerability

Please report vulnerabilities **privately** via GitHub's security
advisory flow ("Security" → "Report a vulnerability" on this repository).
Do **not** open a public issue for a security report.

You can expect an acknowledgment within a week (best effort) and a fix
or a mitigation plan agreed with you before any public disclosure.

## Scope notes

The app is local-first, and its threat model reflects that:

- The HTTP server binds to `127.0.0.1` by default and never leaves
  loopback unless explicitly opted in (`NEXUS_CONTAINER=1` inside a
  container). A Host allowlist rejects requests whose `Host` header is
  not expected.
- GitHub access is read-only by construction: a GitHub App scoped to
  `Contents` + `Metadata`, device-flow authentication, credentials
  stored in the OS keyring, revocable from GitHub at any time. What is
  downloaded, where it lives and how to delete it:
  [docs/github-mode.md](docs/github-mode.md).
- The dashboard assumes the person at the keyboard owns the machine.
  Reports about XSS or request forgery *from the local page* are still
  very welcome — in particular anything reachable from a scanned
  repository's content (READMEs, commit messages, roadmap markdown)
  rendered in the UI.

## Release artifacts

macOS and Windows bundles ship **unsigned** for now: Gatekeeper and
SmartScreen will warn on first launch (the README's Install section
documents the exact steps). Verify any download against the per-release
`SHA256SUMS`, or stronger with artifact attestations:

    gh attestation verify <file> -R n3xusforge/nexus-katana

Proper signing (codesign + notarization on macOS, Authenticode on
Windows) is planned.
