# Security Policy

## Reporting a Vulnerability

**Do not open a public issue for security vulnerabilities.**

Report privately via GitHub's private vulnerability reporting:
<https://github.com/NormB/opensips-lsp/security/advisories/new>

Include a description, steps to reproduce or proof of concept, an
impact assessment, and (optionally) your name/handle for credit.

## Response Timeline

| Stage | Target |
|-------|--------|
| Acknowledgment | 48 hours |
| Initial assessment | 7 days |
| Fix for critical issues | 30 days |
| Public disclosure | After fix is released |

## Scope

- **The `-C` execution model** — the server runs `opensips -C` on the
  opened file, which dlopens the modules that file loads. Bypasses of
  the documented opt-out (`opensipsPath` empty), or ways to make the
  server run `-C` on files/paths the user did not open, are in scope.
- **The no-network property** — the server links no HTTP client and
  opens no sockets; it speaks to the editor over stdin/stdout. Any
  path by which configuration content, file paths, or environment
  values reach the network is a vulnerability, not a feature request.
- **Parser robustness** — crafted cfg text, docbook/markdown module
  docs, or `opensips -C` output that crashes the server or corrupts
  its responses (all three parsers are fuzz-adjacent surfaces; they
  must fail closed).
- **Subprocess handling** — argument injection into the `opensips`
  invocation, or resource exhaustion that survives the timeout and
  serialization bounds.

## Out of scope

- Vulnerabilities in OpenSIPS itself (report to the OpenSIPS project).
- Code execution caused by opening an untrusted cfg *with diagnostics
  deliberately enabled* — that is the documented trust model; see the
  Security section of `docs/ADMIN.md`.

## Advisories that do not affect this project

None at present.

[GHSA-g3hv-75wg-m249](https://osv.dev/GHSA-g3hv-75wg-m249) (minimatch
pattern amplification) was listed here while the VS Code extension
resolved minimatch 10.2.6 through vscode-languageclient 11. The
extension now uses vscode-languageclient 12.0.0, which resolves
minimatch 11.0.10. Neither that advisory nor
[GHSA-c859-jr93-m5j4](https://osv.dev/GHSA-c859-jr93-m5j4)
(`minimatch.escape()`, fixed in 11.0.8) covers that release, so the
ignore entry in `client/osv-scanner.toml` is gone.

CI's hooks job and the push hook run osv-scanner over every
tracked JavaScript lockfile (`scripts/gate.sh npm-audit`). They fail on
any advisory in [osv.dev](https://osv.dev/) that covers a locked
version, these two included, unless an ignore entry in force says why
the project is not affected. `CONTRIBUTING.md` describes the entry and
the checks on it.

## Verifying a release

Releases after v0.28.0 attach three files that prove where every asset
came from. The `publish` job in `.github/workflows/release.yml` makes
them from its own short-lived OpenID Connect identity. No signing key
is stored anywhere.

| File | What it is |
|---|---|
| `SHA256SUMS.txt` | The SHA-256 of every archive and `.vsix` in the release |
| `SHA256SUMS.txt.sigstore.json` | A keyless Sigstore signature over `SHA256SUMS.txt` |
| `opensips-lsp-<tag>.intoto.jsonl` | The SLSA build provenance for every asset, as a Sigstore bundle |

Check the signature with [cosign](https://docs.sigstore.dev/cosign/system_config/installation/),
then check your download against the signed list:

```sh
cosign verify-blob SHA256SUMS.txt \
    --bundle SHA256SUMS.txt.sigstore.json \
    --certificate-identity-regexp '^https://github\.com/NormB/opensips-lsp/\.github/workflows/release\.yml@refs/tags/v' \
    --certificate-oidc-issuer https://token.actions.githubusercontent.com
sha256sum -c SHA256SUMS.txt --ignore-missing
```

Or check the provenance of one asset with the
[GitHub CLI](https://cli.github.com/) 2.49 or newer:

```sh
gh attestation verify opensips-lsp-<tag>-x86_64-linux-gnu.tar.gz \
    --bundle opensips-lsp-<tag>.intoto.jsonl --repo NormB/opensips-lsp
```

The `publish` job runs both checks before it creates the release, so a
release whose files do not verify is never published.

After v0.28.12 the macOS files are added to a release when they are ready,
with files of their own: `SHA256SUMS-macos.txt`, its `.sigstore.json` and
`opensips-lsp-<tag>-macos.intoto.jsonl`. The same commands check them, with those
names.

The files are built once, in the run of `release-build.yml` on the version
pull request, and the release run publishes those bytes after it compared
their source tree and their SHA-256. The provenance therefore names the
release run and the tag: it says who checked, signed and published the
files. When the pull request did not build them, the release run does.

## Data handling

No configuration content leaves the machine. There is no telemetry,
no analytics, no crash reporting, no update check, and no model in the
product — hover and completion text is parsed from OpenSIPS's own
documentation on disk. The server reads the cfg and its include
closure plus the source tree you configure, writes a documentation
cache under `cacheDir`, and executes exactly one external program:
your `opensips` binary, for `-C` diagnostics. The Data handling
section of `README.md` has the full account, including the
`trace.server` caveat.
