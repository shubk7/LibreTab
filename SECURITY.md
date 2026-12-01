# Security policy

## Reporting a vulnerability

Please **do not** open a public issue for a security problem. Use GitHub's
private vulnerability reporting: the repository's **Security** tab ->
**Advisories** -> **Report a vulnerability**.

Include:

- the commit or version you tested,
- the platform (Linux/Windows/Android) and how you were connected (ADB, Wi-Fi,
  USB),
- steps to reproduce, or a proof of concept,
- what an attacker gains (screen content, injected input, key material,
  code execution, ...).

LibreTab is maintained by one person in their spare time, so responses are best
effort. You will get an acknowledgement, an assessment of the issue, and a fix or
a documented reason why it is out of scope. Please give the maintainer time to
fix the issue before disclosing it publicly.

## Scope

In scope: the protocol and pairing, key storage, the daemon's IPC, input
injection, and anything that exposes screen content or lets an attacker drive
the tablet or the host.

Out of scope: attacks that already require root or an unlocked device, denial
of service, and issues in third-party code (report those upstream; if a
dependency needs an urgent bump here, do tell us).

The threat model and the mechanisms that are supposed to stop each attack are
documented in [docs/SECURITY.md](docs/SECURITY.md). If you find a gap between
that document and the code, that gap is a bug.

## Supported versions

LibreTab has not reached 1.0. Only `main` is supported; there are no stable
release branches to backport fixes to yet.
